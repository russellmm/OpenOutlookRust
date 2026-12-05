//! Search across folders (port of op_search.c / pstsearch.py).
//!
//! Query syntax (case- and accent-insensitive; all terms must match):
//!   word   "exact phrase"   -word   from:x to:x cc:x subject:x body:x   has:attachment   is:unread|is:read
//!   after:YYYY-MM-DD  before:YYYY-MM-DD   folder:NAME
//! Row-level fields come from the contents tables (fast); body terms open each message.

use std::sync::atomic::Ordering;

use crate::error::{bail, Result};
use crate::ltp::Tc;
use crate::msg::strip_subject_prefix;
use crate::ndb::{Pst, NID_ROOT};
use crate::types::{SearchHit, SearchOptions, MSGFLAG_HASATTACH};
use crate::util::filetime_to_iso;

fn fold(s: &str) -> String {
    openpst_text::fold_str(s)
}

fn fold_contains(hay: &str, needle: &str) -> bool {
    hay.as_bytes().windows(needle.len().max(1)).any(|w| w == needle.as_bytes()) || needle.is_empty()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Any,
    From,
    To,
    Cc,
    Subject,
    Body,
}

struct QTerm {
    field: Field,
    neg: bool,
    text: String,
}

#[derive(Default)]
struct Query {
    t: Vec<QTerm>,
    has_att: bool,
    att: bool,
    has_unread: bool,
    unread: bool,
    after: Option<i64>,
    before: Option<i64>,
    folder: Option<String>,
    err: Option<String>,
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

/// shlex.split(posix=True)-like tokenizer; None on an unbalanced quote / lone backslash.
fn split_posix(s: &[u8]) -> Option<Vec<Vec<u8>>> {
    let n = s.len();
    let mut v = Vec::new();
    let mut cur = Vec::new();
    let mut in_tok = false;
    let mut i = 0;
    while i < n {
        let c = s[i];
        if is_ws(c) {
            if in_tok {
                v.push(std::mem::take(&mut cur));
                in_tok = false;
            }
        } else if c == b'\\' {
            if i + 1 >= n {
                return None;
            }
            i += 1;
            cur.push(s[i]);
            in_tok = true;
        } else if c == b'\'' {
            in_tok = true;
            let mut j = i + 1;
            while j < n && s[j] != b'\'' {
                cur.push(s[j]);
                j += 1;
            }
            if j >= n {
                return None;
            }
            i = j;
        } else if c == b'"' {
            in_tok = true;
            let mut j = i + 1;
            while j < n && s[j] != b'"' {
                if s[j] == b'\\' && j + 1 < n && (s[j + 1] == b'"' || s[j + 1] == b'\\') {
                    j += 1;
                }
                cur.push(s[j]);
                j += 1;
            }
            if j >= n {
                return None;
            }
            i = j;
        } else {
            cur.push(c);
            in_tok = true;
        }
        i += 1;
    }
    if in_tok {
        v.push(cur);
    }
    Some(v)
}

/// Whitespace split (fallback when quotes do not balance).
fn split_ws(s: &[u8]) -> Vec<Vec<u8>> {
    s.split(|&c| is_ws(c)).filter(|t| !t.is_empty()).map(|t| t.to_vec()).collect()
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - (m <= 2) as i64;
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = (y - era * 400) as u32;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// "YYYY-MM-DD" (month / day may have one digit) to the FILETIME of that midnight (UTC).
fn parse_date(s: &[u8]) -> Option<i64> {
    let at = |k: usize| s.get(k).copied().unwrap_or(0);
    let mut k = 0;
    let (mut y, mut m, mut d) = (0i32, 0u32, 0u32);
    while k < 4 {
        if !at(k).is_ascii_digit() {
            return None;
        }
        y = y * 10 + (at(k) - b'0') as i32;
        k += 1;
    }
    if at(k) != b'-' {
        return None;
    }
    k += 1;
    let mut digits = 0;
    while at(k).is_ascii_digit() && digits < 2 {
        m = m * 10 + (at(k) - b'0') as u32;
        k += 1;
        digits += 1;
    }
    if digits == 0 || at(k) != b'-' {
        return None;
    }
    k += 1;
    digits = 0;
    while at(k).is_ascii_digit() && digits < 2 {
        d = d * 10 + (at(k) - b'0') as u32;
        k += 1;
        digits += 1;
    }
    if digits == 0 || k != s.len() {
        return None;
    }
    const DIM: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if y < 1 || !(1..=12).contains(&m) || d < 1 {
        return None;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    if d > DIM[m as usize - 1] + (m == 2 && leap) as u32 {
        return None;
    }
    Some((days_from_civil(y as i64, m, d) * 86400 + 11_644_473_600) * 10_000_000)
}

fn parse_query(text: &str) -> Query {
    let mut q = Query::default();
    // typographic double quotes count as plain ones
    let norm = text.replace(['\u{201C}', '\u{201D}'], "\"");
    let toks = split_posix(norm.as_bytes()).unwrap_or_else(|| split_ws(norm.as_bytes()));
    const KEYS: [&str; 10] = ["from", "to", "cc", "subject", "body", "has", "is", "after", "before", "folder"];
    for tok in toks {
        let tok = String::from_utf8_lossy(&tok).into_owned();
        let mut t = tok.as_str();
        let neg = t.len() >= 2 && t.starts_with('-');
        if neg {
            t = &t[1..];
        }
        let mut key = 0;
        let colon = t.find(':');
        if let Some(c) = colon {
            if c < 16 {
                let kb = &t[..c];
                if let Some(k) = KEYS.iter().position(|k| kb.eq_ignore_ascii_case(k)) {
                    key = k + 1;
                }
            }
        }
        if key != 0 {
            let v = &t[colon.expect("colon") + 1..];
            match key {
                6 => {
                    if crate::util::ci_prefix(v.as_bytes(), b"attach") {
                        q.has_att = true;
                        q.att = !neg;
                    }
                }
                7 => {
                    let unread = v.eq_ignore_ascii_case("unread");
                    if unread || v.eq_ignore_ascii_case("read") {
                        q.has_unread = true;
                        q.unread = unread != neg;
                    }
                }
                8 | 9 => match parse_date(v.as_bytes()) {
                    None => {
                        let short: String = v.bytes().take(40).map(|b| b as char).collect();
                        q.err = Some(format!("bad date \"{short}\" (use YYYY-MM-DD)"));
                    }
                    Some(ft) if key == 8 => q.after = Some(ft),
                    Some(ft) => q.before = Some(ft),
                },
                10 => q.folder = Some(fold(v)),
                _ => {
                    if !v.is_empty() {
                        let field = match key {
                            1 => Field::From,
                            2 => Field::To,
                            3 => Field::Cc,
                            4 => Field::Subject,
                            _ => Field::Body,
                        };
                        q.t.push(QTerm { field, neg, text: fold(v) });
                    }
                }
            }
        } else if !t.is_empty() {
            q.t.push(QTerm { field: Field::Any, neg, text: fold(t) });
        }
    }
    q
}

struct SFolder {
    nid: u32,
    path: String,
    in_deleted: bool,
}

impl Pst {
    fn collect_folders(&self, parent: u32, prefix: &str, in_del: bool, depth: u32, v: &mut Vec<SFolder>) {
        if depth > 64 {
            return;
        }
        let Ok(kids) = self.folder_children(parent) else { return };
        for k in kids {
            let path = if prefix.is_empty() { k.name.clone() } else { format!("{prefix}/{}", k.name) };
            let d = in_del || (self.deleted != 0 && k.nid == self.deleted);
            v.push(SFolder { nid: k.nid, path: path.clone(), in_deleted: d });
            self.collect_folders(k.nid, &path, d, depth + 1, v);
        }
    }

    /// Searches the whole store (or `opts.folders`). Hits come in folder order (depth first, folders sorted by name), then in
    /// table order. An empty query finds nothing; a bad date is an `Arg` error.
    pub fn search(&self, query: &str, opts: &SearchOptions<'_>) -> Result<Vec<SearchHit>> {
        let q = parse_query(query);
        if let Some(e) = q.err {
            bail!(Arg, "{e}");
        }
        let empty = q.t.is_empty() && !q.has_att && !q.has_unread && q.after.is_none() && q.before.is_none() && q.folder.is_none();
        if empty {
            return Ok(Vec::new());
        }
        let any_unfielded = q.t.iter().any(|t| t.field == Field::Any);
        let needs_body_field = q.t.iter().any(|t| t.field == Field::Body);
        let need_body = needs_body_field || (opts.search_body && any_unfielded);
        let mut fl = Vec::new();
        self.collect_folders(NID_ROOT, "", false, 0, &mut fl);
        let cancelled = || opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed) != 0);
        let only = opts.folders.filter(|f| !f.is_empty());
        let mut hits = Vec::new();
        let mut stop = false;
        for f in &fl {
            if stop || cancelled() {
                break;
            }
            if opts.skip_deleted && f.in_deleted {
                continue;
            }
            if let Some(only) = only {
                if !only.contains(&f.nid) {
                    continue;
                }
            }
            if let Some(qf) = &q.folder {
                if !fold_contains(&fold(&f.path), qf) {
                    continue;
                }
            }
            let Ok(node) = self.node_get((f.nid & !0x1F) | 0x0E) else { continue };
            let Ok(tc) = Tc::open(self, &node) else { continue };
            let (c_subj, c_from, c_from2, c_to, c_cc) = (tc.col(0x0037), tc.col(0x0042), tc.col(0x0C1A), tc.col(0x0E04), tc.col(0x0E03));
            let (c_sent, c_recv, c_flags, c_size) = (tc.col(0x0039), tc.col(0x0E06), tc.col(0x0E07), tc.col(0x0E08));
            let cell_text = |row: &[u8], col: Option<usize>, subject: bool| -> Option<String> {
                let mut s = tc.cell_str(self, row, col, 0)?;
                if subject {
                    strip_subject_prefix(&mut s);
                }
                Some(s)
            };
            for ri in 0..tc.nrows() {
                if cancelled() {
                    stop = true;
                    break;
                }
                let Some(row) = tc.row(ri) else { continue };
                let mflags = tc.cell_i64(self, row, c_flags, 0) as u32;
                if q.has_unread && (mflags & 1 == 0) != q.unread {
                    continue;
                }
                if q.has_att && (mflags & MSGFLAG_HASATTACH != 0) != q.att {
                    continue;
                }
                let sent = tc.cell_i64(self, row, c_sent, 0);
                let recv = tc.cell_i64(self, row, c_recv, 0);
                if q.after.is_some() || q.before.is_some() {
                    let d = if sent != 0 { sent } else { recv };
                    if d == 0 {
                        continue;
                    }
                    if q.after.is_some_and(|a| d < a) || q.before.is_some_and(|b| d >= b) {
                        continue;
                    }
                }
                // folded fields, computed on first use
                let mut lazy: [Option<String>; 4] = Default::default();
                let mut field = |which: usize| -> String {
                    lazy[which]
                        .get_or_insert_with(|| {
                            let joined = match which {
                                0 => cell_text(row, c_subj, true).unwrap_or_default(),
                                1 => format!(
                                    "{} {}",
                                    cell_text(row, c_from, false).unwrap_or_default(),
                                    cell_text(row, c_from2, false).unwrap_or_default()
                                ),
                                2 => cell_text(row, c_to, false).unwrap_or_default(),
                                _ => cell_text(row, c_cc, false).unwrap_or_default(),
                            };
                            fold(&joined)
                        })
                        .clone()
                };
                let mut term_in_row = |t: &QTerm, f: Field| -> bool {
                    match f {
                        Field::Subject => fold_contains(&field(0), &t.text),
                        Field::From => fold_contains(&field(1), &t.text),
                        Field::To => fold_contains(&field(2), &t.text),
                        Field::Cc => fold_contains(&field(3), &t.text),
                        _ => (0..4).any(|w| fold_contains(&field(w), &t.text)),
                    }
                };
                let mut body: Option<Option<String>> = None;
                let mut ok = true;
                for t in &q.t {
                    let found = if t.field == Field::Body || (t.field == Field::Any && need_body && !term_in_row(t, Field::Any)) {
                        let b = body.get_or_insert_with(|| {
                            let m = self.open_message(tc.rowid[ri]).ok()?;
                            m.text_body().map(|s| fold(&s))
                        });
                        b.as_deref().is_some_and(|b| fold_contains(b, &t.text))
                    } else {
                        term_in_row(t, t.field)
                    };
                    if found == t.neg {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
                let subject = cell_text(row, c_subj, true).unwrap_or_default();
                let mut sender = cell_text(row, c_from, false).unwrap_or_default();
                if sender.is_empty() {
                    sender = cell_text(row, c_from2, false).unwrap_or_default();
                }
                hits.push(SearchHit {
                    nid: tc.rowid[ri],
                    folder: f.nid,
                    flags: mflags,
                    is_read: mflags & 1 != 0,
                    has_attachments: mflags & MSGFLAG_HASATTACH != 0,
                    sent,
                    sent_iso: filetime_to_iso(sent),
                    received: recv,
                    received_iso: filetime_to_iso(recv),
                    size: tc.cell_i64(self, row, c_size, 0),
                    folder_path: f.path.clone(),
                    subject,
                    sender,
                    to: cell_text(row, c_to, false).unwrap_or_default(),
                });
                if opts.limit != 0 && hits.len() >= opts.limit as usize {
                    stop = true;
                    break;
                }
            }
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_parsing() {
        let q = parse_query("from:Bob \u{201C}big deal\u{201D} -spam is:unread after:2024-1-5");
        assert_eq!(q.t.len(), 3);
        assert!(q.t[0].field == Field::From && q.t[0].text == "bob");
        assert_eq!(q.t[1].text, "big deal");
        assert!(q.t[2].neg);
        assert!(q.has_unread && q.unread);
        assert_eq!(q.after, Some((days_from_civil(2024, 1, 5) * 86400 + 11_644_473_600) * 10_000_000));
        assert!(parse_query("before:2024-02-30").err.is_some());
    }
}
