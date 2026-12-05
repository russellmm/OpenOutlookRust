//! Rich Text (RTF) to HTML / plain text, HTML to plain text (port of op_rtf.c, which ports pstrtf.py and pstcore).
//!
//! Input bytes >= 0x80 outside \'hh escapes are Latin-1 characters, \'hh escapes use the document / font code page, \uN is Unicode.
//! The work is done on bytes, like the C code, and turned into a `String` at the end.

use crate::error::Result;
use crate::util::{ansi_to_utf8, ci_prefix};

// ---- string builder (UTF-8 bytes) -------------------------------------------------------------------------------------

#[derive(Default)]
struct Sb {
    v: Vec<u8>,
    hi: u32,
}

impl Sb {
    fn raw_cp(&mut self, cp: u32) {
        let c = char::from_u32(cp).unwrap_or('\u{FFFD}');
        let mut b = [0u8; 4];
        self.v.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
    }
    fn flush_hi(&mut self) {
        if self.hi != 0 {
            self.hi = 0;
            self.raw_cp(0xFFFD);
        }
    }
    /// One code point; UTF-16 surrogates given as two calls are joined, lone ones become U+FFFD.
    fn cp(&mut self, mut cp: u32) {
        if (0xD800..0xDC00).contains(&cp) {
            self.flush_hi();
            self.hi = cp;
            return;
        }
        if (0xDC00..0xE000).contains(&cp) {
            if self.hi != 0 {
                cp = 0x10000 + ((self.hi - 0xD800) << 10) + (cp - 0xDC00);
                self.hi = 0;
            } else {
                cp = 0xFFFD;
            }
        } else {
            self.flush_hi();
        }
        if cp > 0x10FFFF {
            cp = 0xFFFD;
        }
        self.raw_cp(cp);
    }
    fn cat(&mut self, s: &[u8]) {
        self.flush_hi();
        self.v.extend_from_slice(s);
    }
    fn puts(&mut self, s: &str) {
        self.cat(s.as_bytes());
    }
    fn putc(&mut self, c: u8) {
        self.cat(&[c]);
    }
    fn take(&mut self) -> Vec<u8> {
        self.flush_hi();
        std::mem::take(&mut self.v)
    }
    fn len(&self) -> usize {
        self.v.len()
    }
    fn clear(&mut self) {
        self.v.clear();
    }
    /// HTML escape like Python's html.escape(s, quote=True); tabs become an em space (the RTF renderer shows them so).
    fn escape(&mut self, s: &[u8]) {
        let mut start = 0;
        for i in 0..=s.len() {
            let rep = if i < s.len() {
                match s[i] {
                    b'&' => Some("&amp;"),
                    b'<' => Some("&lt;"),
                    b'>' => Some("&gt;"),
                    b'"' => Some("&quot;"),
                    b'\'' => Some("&#x27;"),
                    b'\t' => Some("&emsp;"),
                    _ => None,
                }
            } else {
                None
            };
            if rep.is_some() || i == s.len() {
                self.cat(&s[start..i]);
                if let Some(r) = rep {
                    self.puts(r);
                }
                start = i + 1;
            }
        }
    }
}

const RTF_CP1252: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019,
    0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

fn is_alpha(c: u8) -> bool {
    c.is_ascii_alphabetic()
}
fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}
fn hexval(c: u8) -> i32 {
    match c {
        b'0'..=b'9' => (c - b'0') as i32,
        b'a'..=b'f' => (c - b'a' + 10) as i32,
        b'A'..=b'F' => (c - b'A' + 10) as i32,
        _ => -1,
    }
}

fn has_fromhtml(s: &[u8]) -> bool {
    let lim = s.len().min(2000);
    s[..lim].windows(9).any(|w| w == b"\\fromhtml")
}

// ---- RTF with encapsulated HTML (\fromhtml1) and plain text extraction ------------------------------------------------

#[derive(Clone, Copy)]
struct PlainState {
    skip: bool,
    htmlrtf: bool,
    in_tag: bool,
    uc: i64,
}

/// Returns UTF-8 bytes and whether the result is HTML (de-encapsulated) rather than plain text.
fn rtf_plain(s: &[u8]) -> (Vec<u8>, bool) {
    let n = s.len();
    let mut out = Sb::default();
    let mut cur = PlainState { skip: false, htmlrtf: false, in_tag: false, uc: 1 };
    let mut stack: Vec<PlainState> = Vec::new();
    let fh = has_fromhtml(s);
    // characters still to skip after \uN
    let mut pending: i64 = 0;
    let mut i = 0;
    while i < n {
        let c = s[i];
        let emit_ok = !cur.skip && !(fh && cur.htmlrtf);
        if c == b'{' {
            stack.push(cur);
            i += 1;
            pending = 0;
            if i + 1 < n && s[i] == b'\\' && s[i + 1] == b'*' {
                let mut m = i + 2;
                while m < n && s[m] == b' ' {
                    m += 1;
                }
                if fh && s[m..].starts_with(b"\\htmltag") {
                    cur.in_tag = true;
                } else if (fh && s[m..].starts_with(b"\\mhtmltag")) || !(fh && cur.in_tag) {
                    cur.skip = true;
                }
            }
        } else if c == b'}' {
            if let Some(st) = stack.pop() {
                cur = st;
            }
            pending = 0;
            i += 1;
        } else if c == b'\\' {
            i += 1;
            if i >= n {
                break;
            }
            let ch = s[i];
            if ch == b'\\' || ch == b'{' || ch == b'}' {
                if emit_ok {
                    out.putc(ch);
                }
                i += 1;
            } else if ch == b'\'' {
                let h1 = if i + 1 < n { hexval(s[i + 1]) } else { -1 };
                let h2 = if i + 2 < n { hexval(s[i + 2]) } else { -1 };
                i = (i + 3).min(n);
                if pending != 0 {
                    pending -= 1;
                } else if emit_ok && h1 >= 0 && h2 >= 0 {
                    let v = (h1 * 16 + h2) as u32;
                    if !(0x80..0xA0).contains(&v) {
                        out.cp(v);
                    } else if RTF_CP1252[(v - 0x80) as usize] != 0 {
                        out.cp(RTF_CP1252[(v - 0x80) as usize] as u32);
                    }
                }
            } else if ch == b'*' || ch == b'\r' || ch == b'\n' {
                i += 1;
            } else {
                let mut j = i;
                while j < n && is_alpha(s[j]) {
                    j += 1;
                }
                let word = &s[i..j];
                let mut k = j;
                let mut has_p = false;
                let mut p: i64 = 0;
                if k < n && (s[k] == b'-' || is_digit(s[k])) {
                    let neg = s[k] == b'-';
                    if neg {
                        k += 1;
                    } else {
                        has_p = true;
                    }
                    while k < n && is_digit(s[k]) {
                        has_p = true;
                        if p < 100_000_000 {
                            p = p * 10 + (s[k] - b'0') as i64;
                        }
                        k += 1;
                    }
                    if neg {
                        p = -p;
                    }
                }
                if k < n && s[k] == b' ' {
                    k += 1;
                }
                i = k;
                if word.is_empty() {
                    // control symbol such as \~ : nothing consumed, the next loop turn treats the character as text (as Python)
                } else if word == b"htmlrtf" {
                    cur.htmlrtf = !(has_p && p == 0);
                } else if matches!(word, b"fonttbl" | b"colortbl" | b"stylesheet" | b"info" | b"pict" | b"header" | b"footer") {
                    cur.skip = true;
                } else if word == b"uc" && has_p {
                    cur.uc = p;
                } else if word == b"u" && has_p && !cur.skip {
                    let v = if p < 0 { p + 65536 } else { p };
                    if v > 0 {
                        out.cp(v as u32);
                    }
                    pending = cur.uc;
                } else if !cur.skip && !fh {
                    match word {
                        b"par" | b"line" => out.putc(b'\n'),
                        b"tab" => out.putc(b'\t'),
                        b"emdash" => out.cp(0x2014),
                        b"endash" => out.cp(0x2013),
                        _ => {}
                    }
                }
            }
        } else {
            if c != b'\r' && c != b'\n' {
                if pending != 0 {
                    pending -= 1;
                } else if !cur.skip && !(fh && cur.htmlrtf && !cur.in_tag) {
                    out.cp(c as u32);
                }
            }
            i += 1;
        }
    }
    (out.take(), fh)
}

// ---- HTML -> plain text (drop script/style, tags become a space, entities are decoded) ---------------------------------

/// Decodes one reference starting at s[0] == '&'; returns the number of input bytes consumed (0 = not a reference).
fn decode_entity(s: &[u8], out: &mut Sb) -> usize {
    let n = s.len();
    if n < 3 {
        return 0;
    }
    if s[1] == b'#' {
        let mut i = 2;
        let mut hex = false;
        if i < n && (s[i] == b'x' || s[i] == b'X') {
            hex = true;
            i += 1;
        }
        let st = i;
        let mut v: u64 = 0;
        while i < n && (if hex { hexval(s[i]) >= 0 } else { is_digit(s[i]) }) {
            if v < 0x100_0000 {
                v = v * if hex { 16 } else { 10 } + if hex { hexval(s[i]) as u64 } else { (s[i] - b'0') as u64 };
            }
            i += 1;
        }
        if i == st {
            return 0;
        }
        if i < n && s[i] == b';' {
            i += 1;
        }
        let mut cp = v as u32;
        if v == 0 || v > 0x10FFFF || (0xD800..0xE000).contains(&v) {
            cp = 0xFFFD;
        } else if v == 0x0D {
            cp = b'\r' as u32;
        } else if (0x80..=0x9F).contains(&v) {
            let m = RTF_CP1252[(v - 0x80) as usize];
            cp = if m != 0 { m as u32 } else { v as u32 };
        }
        if (1..=8).contains(&cp)
            || cp == 0xB
            || (0xE..=0x1F).contains(&cp)
            || (0x7F..=0x9F).contains(&cp)
            || (0xFDD0..=0xFDEF).contains(&cp)
            || cp & 0xFFFE == 0xFFFE
        {
            return i; // Python drops these
        }
        out.cp(cp);
        return i;
    }
    let mut i = 1;
    while i < n && i < 33 && !b"\t\n\x0c <&#;\0".contains(&s[i]) {
        i += 1;
    }
    let nl = i - 1;
    if nl == 0 {
        return 0;
    }
    let lookup = |name: &[u8]| std::str::from_utf8(name).ok().and_then(openpst_text::html_entity);
    if i < n && s[i] == b';' {
        if let Some((val, _)) = lookup(&s[1..1 + nl]) {
            out.puts(val);
            return i + 1;
        }
    }
    // longest legacy name that is a prefix (valid without ';')
    let mut l = nl;
    while l >= 2 {
        if let Some((val, true)) = lookup(&s[1..1 + l]) {
            out.puts(val);
            return 1 + l;
        }
        l -= 1;
    }
    0
}

/// Pass 1: <script ...>...</script> and <style ...>...</style> blocks become one space (also inside comments, like the regex).
fn drop_blocks(h: &[u8]) -> Vec<u8> {
    let n = h.len();
    let mut out = Sb::default();
    let mut i = 0;
    while i < n {
        let Some(q) = h[i..].iter().position(|&c| c == b'<') else {
            out.cat(&h[i..]);
            break;
        };
        let lt = i + q;
        out.cat(&h[i..lt]);
        let rest = &h[lt + 1..];
        let nm: Option<&[u8]> = if ci_prefix(rest, b"script") {
            Some(b"script")
        } else if ci_prefix(rest, b"style") {
            Some(b"style")
        } else {
            None
        };
        let mut skip_to = 0;
        if let Some(nm) = nm {
            let nl = nm.len();
            let mut k = lt + 1 + nl;
            while k + 3 + nl <= n {
                if h[k] == b'<' && h[k + 1] == b'/' && ci_prefix(&h[k + 2..], nm) && h[k + 2 + nl] == b'>' {
                    skip_to = k + 3 + nl;
                    break;
                }
                k += 1;
            }
        }
        if skip_to != 0 {
            out.putc(b' ');
            i = skip_to;
        } else {
            out.putc(b'<');
            i = lt + 1;
        }
    }
    out.take()
}

fn html_to_text_bytes(h0: &[u8]) -> Vec<u8> {
    let h = drop_blocks(h0);
    let n = h.len();
    let mut out = Sb::default();
    let mut i = 0;
    while i < n {
        let c = h[i];
        if c == b'<' {
            let mut k = i + 1;
            while k < n && h[k] != b'>' {
                k += 1;
            }
            if k < n && k > i + 1 {
                out.putc(b' ');
                i = k + 1;
                continue;
            }
            out.putc(c);
            i += 1;
        } else if c == b'&' {
            let used = decode_entity(&h[i..], &mut out);
            if used != 0 {
                i += used;
            } else {
                out.putc(c);
                i += 1;
            }
        } else {
            let mut j = i;
            while j < n && h[j] != b'<' && h[j] != b'&' {
                j += 1;
            }
            out.cat(&h[i..j]);
            i = j;
        }
    }
    out.take()
}

// ---- RTF -> HTML with formatting (pstrtf.py) -----------------------------------------------------------------------------

enum Tok {
    Text(Vec<u8>),
    Hex(u8),
    Ctrl { w: String, has_p: bool, p: i32 },
    Group(Vec<Tok>),
}

impl Tok {
    fn is_w(&self, word: &str) -> bool {
        matches!(self, Tok::Ctrl { w, .. } if w == word)
    }
    fn ctrl_word(&self) -> Option<&str> {
        match self {
            Tok::Ctrl { w, .. } => Some(w),
            _ => None,
        }
    }
}

const MAX_DEPTH: usize = 256;

fn ctrl(w: &str) -> Tok {
    Tok::Ctrl { w: w.to_string(), has_p: false, p: 0 }
}

fn tokenize(s: &[u8]) -> Vec<Tok> {
    let n = s.len();
    let mut stack: Vec<Vec<Tok>> = vec![Vec::new()];
    let mut buf = Sb::default();
    let flush = |stack: &mut Vec<Vec<Tok>>, buf: &mut Sb| {
        if buf.len() != 0 {
            let t = buf.take();
            stack.last_mut().expect("stack").push(Tok::Text(t));
        }
        buf.clear();
        buf.hi = 0;
    };
    let mut i = 0;
    while i < n {
        let ch = s[i];
        if ch == b'{' {
            flush(&mut stack, &mut buf);
            if stack.len() > MAX_DEPTH {
                break; // absurdly deep: stop here, keep what we have
            }
            stack.push(Vec::new());
            i += 1;
        } else if ch == b'}' {
            flush(&mut stack, &mut buf);
            if stack.len() > 1 {
                let g = stack.pop().expect("stack");
                stack.last_mut().expect("stack").push(Tok::Group(g));
            }
            i += 1;
        } else if ch == b'\\' {
            i += 1;
            if i >= n {
                break;
            }
            let c = s[i];
            if is_alpha(c) {
                let mut j = i;
                while j < n && is_alpha(s[j]) && j - i < 32 {
                    j += 1;
                }
                let mut k = j;
                if k < n && (s[k] == b'-' || is_digit(s[k])) {
                    k += 1;
                    while k < n && is_digit(s[k]) {
                        k += 1;
                    }
                }
                let (mut has_p, mut p) = (false, 0i32);
                if k > j && !(k == j + 1 && s[j] == b'-') {
                    has_p = true;
                    let mut q = j;
                    let neg = s[q] == b'-';
                    if neg {
                        q += 1;
                    }
                    let mut v: i64 = 0;
                    while q < k {
                        if v < 1_000_000_000 {
                            v = v * 10 + (s[q] - b'0') as i64;
                        }
                        q += 1;
                    }
                    p = (if neg { -v } else { v }) as i32;
                }
                if k < n && s[k] == b' ' {
                    k += 1;
                }
                flush(&mut stack, &mut buf);
                let w = String::from_utf8_lossy(&s[i..j]).into_owned();
                stack.last_mut().expect("stack").push(Tok::Ctrl { w, has_p, p });
                i = k;
            } else if c == b'\'' {
                flush(&mut stack, &mut buf);
                let h1 = if i + 1 < n { hexval(s[i + 1]) } else { -1 };
                let h2 = if i + 2 < n { hexval(s[i + 2]) } else { -1 };
                if h1 >= 0 && h2 >= 0 {
                    stack.last_mut().expect("stack").push(Tok::Hex((h1 * 16 + h2) as u8));
                }
                i += 3;
            } else if c == b'\\' || c == b'{' || c == b'}' {
                buf.putc(c);
                i += 1;
            } else if c == b'*' {
                flush(&mut stack, &mut buf);
                stack.last_mut().expect("stack").push(ctrl("*"));
                i += 1;
            } else if c == b'~' {
                buf.cp(0xA0);
                i += 1;
            } else if c == b'-' {
                i += 1;
            } else if c == b'_' {
                buf.cp(0x2011);
                i += 1;
            } else if c == b'\r' || c == b'\n' {
                flush(&mut stack, &mut buf);
                stack.last_mut().expect("stack").push(ctrl("par"));
                i += 1;
            } else {
                i += 1;
            }
        } else if ch == b'\r' || ch == b'\n' {
            i += 1;
        } else {
            while i < n && !matches!(s[i], b'{' | b'}' | b'\\' | b'\r' | b'\n') {
                buf.cp(s[i] as u32); // Latin-1
                i += 1;
            }
        }
    }
    flush(&mut stack, &mut buf);
    // unclosed groups belong to their parents
    while stack.len() > 1 {
        let g = stack.pop().expect("stack");
        stack.last_mut().expect("stack").push(Tok::Group(g));
    }
    stack.pop().expect("stack")
}

#[derive(Clone, Copy)]
struct Style {
    b: bool,
    i: bool,
    u: bool,
    s: bool,
    sup: bool,
    sub: bool,
    fs: i32,
    cf: i32,
    hl: i32,
    /// -1 = unset
    f: i32,
    /// 0 none, 1 center, 2 right, 3 justify
    qa: u8,
}

impl Style {
    fn reset() -> Style {
        Style { b: false, i: false, u: false, s: false, sup: false, sub: false, fs: 0, cf: 0, hl: 0, f: -1, qa: 0 }
    }
}

struct FontEnt {
    id: i32,
    name: Vec<u8>,
    charset: i32,
}

struct R {
    fonts: Vec<FontEnt>,
    colors: Vec<[u8; 3]>,
    color_set: Vec<bool>,
    cp: i32,
    out: Sb,
    out_n: usize,
    cur: Sb,
    trows: Sb,
    row_active: bool,
    cells: Vec<Sb>,
    href: Option<Vec<u8>>,
    /// pending UTF-16 high surrogate (first half of a pair written as two uN words)
    hi: u32,
}

fn write_block(dst: &mut Sb, body: &[u8], qa: u8) {
    const AL: [&str; 4] = ["", "center", "right", "justify"];
    if qa != 0 {
        dst.puts("<p style=\"margin:0;text-align:");
        dst.puts(AL[qa as usize]);
        dst.puts("\">");
    } else {
        dst.puts("<p style=\"margin:0\">");
    }
    dst.cat(body);
    dst.puts("</p>");
}

const CHARSET_CP: [(i32, i32); 20] = [
    (0, 1252),
    (1, 1252),
    (2, 42),
    (77, 10000),
    (128, 932),
    (129, 949),
    (130, 1361),
    (134, 936),
    (136, 950),
    (161, 1253),
    (162, 1254),
    (163, 1258),
    (177, 1255),
    (178, 1256),
    (186, 1257),
    (204, 1251),
    (222, 874),
    (238, 1250),
    (254, 437),
    (255, 850),
];

const SKIP_WORDS: [&str; 37] = [
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "header",
    "headerl",
    "headerr",
    "headerf",
    "footer",
    "footerl",
    "footerr",
    "footerf",
    "footnote",
    "listtable",
    "listoverridetable",
    "rsidtbl",
    "generator",
    "private",
    "xmlnstbl",
    "themedata",
    "colorschememapping",
    "datastore",
    "latentstyles",
    "pnseclvl",
    "pgdsctbl",
    "revtbl",
    "protusertbl",
    "userprops",
    "mmathPr",
    "fldinst",
    "bkmkstart",
    "bkmkend",
    "object",
    "shpinst",
    "shptxt",
    "nonshppict",
    "falt",
];

fn special_cp(w: &str) -> u32 {
    match w {
        "emdash" => 0x2014,
        "endash" => 0x2013,
        "emspace" => 0x2003,
        "enspace" => 0x2002,
        "bullet" => 0x2022,
        "lquote" => 0x2018,
        "rquote" => 0x2019,
        "ldblquote" => 0x201C,
        "rdblquote" => 0x201D,
        "tab" => b'\t' as u32,
        "zwj" => 0x200D,
        "zwnj" => 0x200C,
        "ltrmark" => 0x200E,
        "rtlmark" => 0x200F,
        _ => 0,
    }
}

/// Name text without ';' and surrounding whitespace (at most 95 bytes, like the C buffer).
fn clean_name(src: &[u8]) -> Vec<u8> {
    let mut dst: Vec<u8> = Vec::new();
    for &c in src {
        if dst.len() + 1 >= 96 {
            break;
        }
        if c != b';' {
            dst.push(c);
        }
    }
    while dst.last().is_some_and(|&c| c <= b' ') {
        dst.pop();
    }
    let lead = dst.iter().take_while(|&&c| c <= b' ').count();
    dst.drain(..lead);
    dst
}

/// strcat into a 256-byte buffer: appended only while it fits.
fn raw_cat(raw: &mut Vec<u8>, s: &[u8]) {
    // C: strlen(raw) + sl < sizeof raw; strlen stops at an embedded NUL
    let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    raw.truncate(len);
    if len + s.len() < 256 {
        raw.extend_from_slice(s);
    }
}

fn find_hyperlink(s: &[u8]) -> Option<Vec<u8>> {
    let n = s.len();
    let ws = |c: u8| matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0x0b);
    let mut i = 0;
    while i + 9 <= n {
        if !ci_prefix(&s[i..], b"hyperlink") {
            i += 1;
            continue;
        }
        let mut k = i + 9;
        let w0 = k;
        while k < n && ws(s[k]) {
            k += 1;
        }
        if k == w0 {
            i += 1;
            continue;
        }
        if k < n && s[k] == b'"' {
            k += 1;
        }
        let st = k;
        while k < n && s[k] != b'"' && !ws(s[k]) {
            k += 1;
        }
        if k == st {
            i += 1;
            continue;
        }
        return Some(s[st..k].to_vec());
    }
    None
}

fn first_ctrl(g: &[Tok], from: usize) -> Option<&str> {
    g.iter().skip(from).find_map(|t| t.ctrl_word())
}

fn text_of(g: &[Tok], out: &mut Vec<u8>) {
    for t in g {
        match t {
            Tok::Text(s) => out.extend_from_slice(s),
            Tok::Group(sub) => text_of(sub, out),
            _ => {}
        }
    }
}

impl R {
    fn out_begin(&mut self) {
        if self.out_n != 0 {
            self.out.putc(b'\n');
        }
        self.out_n += 1;
    }

    fn flush_table(&mut self) {
        if self.trows.len() == 0 {
            return;
        }
        self.out_begin();
        self.out.puts("<table style=\"border-collapse:collapse\">");
        let t = self.trows.take();
        self.out.cat(&t);
        self.out.puts("</table>");
    }

    fn end_par(&mut self, st: &Style) {
        let body = self.cur.take();
        if self.row_active {
            if self.cells.is_empty() {
                self.cells.push(Sb::default());
            }
            let last = self.cells.last_mut().expect("cell");
            write_block(last, &body, st.qa);
        } else {
            self.flush_table();
            self.out_begin();
            write_block(&mut self.out, &body, st.qa);
        }
    }

    fn find_font(&self, id: i32) -> Option<&FontEnt> {
        self.fonts.iter().find(|f| f.id == id)
    }

    fn set_font(&mut self, id: i32, name: Vec<u8>, charset: i32, overwrite: bool) {
        if let Some(f) = self.fonts.iter_mut().find(|f| f.id == id) {
            if !overwrite {
                return;
            }
            f.charset = charset;
            f.name = name;
            return;
        }
        self.fonts.push(FontEnt { id, name, charset });
    }

    fn parse_fonts(&mut self, g: &[Tok]) {
        for it in g.iter().skip(1) {
            let Tok::Group(sub) = it else { continue };
            let (mut fid, mut charset) = (-1, -1);
            let mut raw = Vec::new();
            for x in sub {
                match x {
                    Tok::Ctrl { w, has_p, p } if w == "f" && *has_p => fid = *p,
                    Tok::Ctrl { w, has_p, p } if w == "fcharset" => charset = if *has_p { *p } else { -1 },
                    Tok::Text(s) => raw_cat(&mut raw, s),
                    _ => {}
                }
            }
            if fid >= 0 {
                self.set_font(fid, clean_name(&raw), charset, true);
            }
        }
        // fonts written without braces: \f0\fnil Arial;
        let (mut fid, mut charset) = (-1, -1);
        let mut raw: Vec<u8> = Vec::new();
        for it in g.iter().skip(1) {
            match it {
                Tok::Ctrl { w, has_p, p } if w == "f" && *has_p => {
                    fid = *p;
                    charset = -1;
                    raw.clear();
                }
                Tok::Ctrl { w, has_p, p } if w == "fcharset" && fid >= 0 => charset = if *has_p { *p } else { -1 },
                Tok::Text(s) if fid >= 0 => {
                    raw_cat(&mut raw, s);
                    let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                    if raw[..len].contains(&b';') {
                        self.set_font(fid, clean_name(&raw[..len]), charset, false);
                        fid = -1;
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_colors(&mut self, g: &[Tok]) {
        let (mut idx, mut have, mut rgb) = (0usize, false, [0i32; 3]);
        for it in g {
            let c = if it.is_w("red") {
                0
            } else if it.is_w("green") {
                1
            } else if it.is_w("blue") {
                2
            } else {
                -1
            };
            if c >= 0 {
                if let Tok::Ctrl { has_p, p, .. } = it {
                    rgb[c as usize] = if *has_p { *p } else { 0 };
                }
                have = true;
            } else if let Tok::Text(s) = it {
                for &ch in s {
                    if ch != b';' {
                        continue;
                    }
                    if have && idx < 1024 {
                        for z in 0..3 {
                            self.colors[idx][z] = rgb[z].clamp(0, 255) as u8;
                        }
                        self.color_set[idx] = true;
                    }
                    have = false;
                    rgb = [0; 3];
                    idx += 1;
                }
            }
        }
    }

    fn prescan(&mut self, items: &[Tok]) {
        for it in items {
            match it {
                Tok::Ctrl { w, has_p, p } if w == "ansicpg" && *has_p && *p != 0 => self.cp = *p,
                Tok::Group(g) if !g.is_empty() => {
                    if g[0].is_w("fonttbl") {
                        self.parse_fonts(g);
                    } else if g[0].is_w("colortbl") || (g[0].is_w("*") && g.len() > 1 && g[1].is_w("colortbl")) {
                        self.parse_colors(g);
                    }
                }
                _ => {}
            }
        }
    }

    fn span(&mut self, st: &Style, text: &[u8]) {
        let mut css = Sb::default();
        if st.fs > 0 {
            css.puts(&format!("font-size:{}.{}pt", st.fs / 2, if st.fs & 1 != 0 { 5 } else { 0 }));
        }
        if st.cf > 0 && st.cf < 1024 && self.color_set[st.cf as usize] {
            let c = self.colors[st.cf as usize];
            let sep = if css.len() != 0 { ";" } else { "" };
            css.puts(&format!("{sep}color:#{:02x}{:02x}{:02x}", c[0], c[1], c[2]));
        }
        if st.hl > 0 && st.hl < 1024 && self.color_set[st.hl as usize] {
            let c = self.colors[st.hl as usize];
            let sep = if css.len() != 0 { ";" } else { "" };
            css.puts(&format!("{sep}background:#{:02x}{:02x}{:02x}", c[0], c[1], c[2]));
        }
        if st.f >= 0 {
            if let Some(f) = self.find_font(st.f) {
                if !f.name.is_empty() {
                    if css.len() != 0 {
                        css.putc(b';');
                    }
                    css.puts("font-family:'");
                    for &c in &f.name {
                        if c != b'"' && c != b'\'' {
                            css.putc(c); // quote-safe inside style=""
                        }
                    }
                    css.puts("'");
                }
            }
        }
        if st.u || st.s {
            if css.len() != 0 {
                css.putc(b';');
            }
            css.puts("text-decoration:");
            if st.u {
                css.puts("underline");
            }
            if st.u && st.s {
                css.putc(b' ');
            }
            if st.s {
                css.puts("line-through");
            }
        }
        let cur = &mut self.cur;
        if css.len() != 0 {
            cur.puts("<span style=\"");
            for &c in &css.v {
                match c {
                    b'&' => cur.puts("&amp;"),
                    b'<' => cur.puts("&lt;"),
                    b'>' => cur.puts("&gt;"),
                    _ => cur.putc(c),
                }
            }
            cur.puts("\">");
        }
        if st.sub {
            cur.puts("<sub>");
        }
        if st.sup {
            cur.puts("<sup>");
        }
        if st.i {
            cur.puts("<i>");
        }
        if st.b {
            cur.puts("<b>");
        }
        cur.escape(text);
        if st.b {
            cur.puts("</b>");
        }
        if st.i {
            cur.puts("</i>");
        }
        if st.sup {
            cur.puts("</sup>");
        }
        if st.sub {
            cur.puts("</sub>");
        }
        if css.len() != 0 {
            cur.puts("</span>");
        }
    }

    fn emit(&mut self, st: &Style, text: &[u8]) {
        if text.is_empty() {
            return;
        }
        if self.hi != 0 {
            // a lone high surrogate
            self.hi = 0;
            self.emit_cp(st, 0xFFFD);
        }
        if let Some(href) = self.href.clone() {
            self.cur.puts("<a href=\"");
            self.cur.escape(&href);
            self.cur.puts("\">");
            self.span(st, text);
            self.cur.puts("</a>");
        } else {
            self.span(st, text);
        }
    }

    fn emit_cp(&mut self, st: &Style, cp: u32) {
        let mut t = Sb::default();
        t.cp(cp);
        let v = t.take();
        self.emit(st, &v);
    }

    /// Value of a Unicode escape (0..65535): UTF-16 surrogate pairs written as two such escapes are joined.
    fn emit_u(&mut self, st: &Style, v: u32) {
        if (0xD800..0xDC00).contains(&v) {
            if self.hi != 0 {
                self.hi = 0;
                self.emit_cp(st, 0xFFFD);
            }
            self.hi = v;
        } else if (0xDC00..0xE000).contains(&v) {
            if self.hi != 0 {
                let cp = 0x10000 + ((self.hi - 0xD800) << 10) + (v - 0xDC00);
                self.hi = 0;
                self.emit_cp(st, cp);
            } else {
                self.emit_cp(st, 0xFFFD);
            }
        } else {
            self.emit_cp(st, v);
        }
    }

    fn flush_hex(&mut self, st: &Style, hex: &mut Vec<u8>, skip: bool, cp: i32) {
        if !hex.is_empty() && !skip {
            // Symbol charset: read as 1252, like the Python code
            let t = ansi_to_utf8(hex, if cp == 42 { 1252 } else { cp as u32 });
            self.emit(st, t.as_bytes());
        }
        hex.clear();
    }

    #[allow(clippy::only_used_in_recursion)] // depth mirrors the C recursion guard
    fn walk(&mut self, g: &[Tok], mut st: Style, depth: u32, mut skip: bool, mut uc: i32, mut cur_cp: i32) {
        let mut uc_skip: i32 = 0;
        let mut hexbuf: Vec<u8> = Vec::with_capacity(64);
        let (mut pict_kind, mut pict_w) = (0, 0);
        let mut pict_hex: Vec<u8> = Vec::new();
        let head = first_ctrl(g, 0);
        if g.first().is_some_and(|t| t.is_w("*")) && first_ctrl(g, 1) != Some("shppict") {
            skip = true; // \*\shppict holds the real PNG/JPEG: keep it
        }
        if let Some(h) = head {
            if SKIP_WORDS.contains(&h) {
                skip = true;
            }
        }
        let is_pict = head == Some("pict");
        let is_fld = head == Some("field");

        for it in g {
            if let Tok::Hex(b) = it {
                if uc_skip != 0 {
                    uc_skip -= 1;
                    continue;
                }
                if hexbuf.len() == 64 {
                    self.flush_hex(&st, &mut hexbuf, skip, cur_cp);
                }
                hexbuf.push(*b);
                continue;
            }
            self.flush_hex(&st, &mut hexbuf, skip, cur_cp);
            match it {
                Tok::Text(s) => {
                    if is_pict {
                        pict_hex.extend(s.iter().filter(|&&c| c > b' '));
                        continue;
                    }
                    let mut t: &[u8] = s;
                    // drop characters (not bytes) that stand in for the \u character
                    while uc_skip != 0 && !t.is_empty() {
                        let c0 = t[0];
                        let l = if c0 >= 0xF0 {
                            4
                        } else if c0 >= 0xE0 {
                            3
                        } else if c0 >= 0xC0 {
                            2
                        } else {
                            1
                        }
                        .min(t.len());
                        t = &t[l..];
                        uc_skip -= 1;
                    }
                    if !skip {
                        self.emit(&st, t);
                    }
                }
                Tok::Group(sub) => {
                    if is_fld {
                        let mut gh = first_ctrl(sub, 0);
                        if gh == Some("*") {
                            gh = first_ctrl(sub, 1);
                        }
                        if gh == Some("fldinst") {
                            let mut ft = Vec::new();
                            text_of(sub, &mut ft);
                            self.href = if ft.is_empty() { None } else { find_hyperlink(&ft) };
                            continue;
                        }
                        if gh == Some("fldrslt") {
                            self.walk(sub, st, depth + 1, skip, uc, cur_cp);
                            self.href = None;
                            continue;
                        }
                    }
                    self.walk(sub, st, depth + 1, skip, uc, cur_cp);
                }
                Tok::Ctrl { w, has_p, p } => {
                    let (w, has_p, p) = (w.as_str(), *has_p, *p);
                    let on = !(has_p && p == 0);
                    if w == "uc" {
                        uc = if has_p { p } else { 1 };
                    } else if w == "u" && has_p && !skip {
                        let v = if p < 0 { p as i64 + 65536 } else { p as i64 };
                        if v > 0 {
                            self.emit_u(&st, v as u32);
                        }
                        uc_skip = uc;
                    } else if is_pict {
                        match w {
                            "pngblip" => pict_kind = 1,
                            "jpegblip" => pict_kind = 2,
                            "picwgoal" if has_p && p != 0 => pict_w = p,
                            _ => {}
                        }
                    } else if skip {
                        continue;
                    } else {
                        match w {
                            "b" => st.b = on,
                            "i" => st.i = on,
                            "ul" | "uld" | "uldb" | "ulw" => st.u = on,
                            "ulnone" => st.u = false,
                            "strike" | "striked" => st.s = on,
                            "super" => {
                                st.sup = true;
                                st.sub = false;
                            }
                            "sub" => {
                                st.sub = true;
                                st.sup = false;
                            }
                            "nosupersub" => {
                                st.sup = false;
                                st.sub = false;
                            }
                            "fs" if has_p && p != 0 => st.fs = p,
                            "cf" => st.cf = if has_p { p } else { 0 },
                            "highlight" | "chcbpat" | "cb" if has_p && p != 0 => st.hl = p,
                            "f" if has_p => {
                                st.f = p;
                                if let Some(f) = self.find_font(p) {
                                    for &(cs, cp) in &CHARSET_CP {
                                        if cs == f.charset {
                                            cur_cp = cp;
                                        }
                                    }
                                }
                            }
                            "plain" => {
                                let a = st.qa;
                                st = Style::reset();
                                st.qa = a;
                            }
                            "pard" | "ql" => st.qa = 0,
                            "qc" => st.qa = 1,
                            "qr" => st.qa = 2,
                            "qj" => st.qa = 3,
                            "par" | "sect" => self.end_par(&st),
                            "line" => self.cur.puts("<br>"),
                            "trowd" => {
                                if !self.row_active {
                                    self.row_active = true;
                                    self.cells.clear();
                                    self.cells.push(Sb::default());
                                }
                            }
                            "cell" => {
                                if self.row_active {
                                    self.end_par(&st);
                                    self.cells.push(Sb::default());
                                }
                            }
                            "row" => {
                                if self.row_active {
                                    self.trows.puts("<tr>");
                                    let cells = std::mem::take(&mut self.cells);
                                    for c in &cells {
                                        if c.len() == 0 {
                                            continue;
                                        }
                                        self.trows.puts("<td style=\"padding:2px 6px;vertical-align:top\">");
                                        self.trows.cat(&c.v);
                                        self.trows.puts("</td>");
                                    }
                                    self.trows.puts("</tr>");
                                    self.row_active = false;
                                }
                            }
                            _ => {
                                let sc = special_cp(w);
                                if sc != 0 {
                                    self.emit_cp(&st, sc);
                                }
                            }
                        }
                    }
                }
                Tok::Hex(_) => unreachable!(),
            }
        }
        self.flush_hex(&st, &mut hexbuf, skip, cur_cp);
        if is_pict && pict_kind != 0 && !pict_hex.is_empty() && !skip && pict_hex.len().is_multiple_of(2) {
            let bin: Option<Vec<u8>> = pict_hex
                .chunks(2)
                .map(|c| {
                    let (a, b) = (hexval(c[0]), hexval(c[1]));
                    (a >= 0 && b >= 0).then(|| (a * 16 + b) as u8)
                })
                .collect();
            if let Some(bin) = bin {
                const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
                self.cur.puts(if pict_kind == 1 { "<img src=\"data:image/png;base64," } else { "<img src=\"data:image/jpeg;base64," });
                let nb = bin.len();
                let mut k = 0;
                while k < nb {
                    let v = (bin[k] as u32) << 16
                        | if k + 1 < nb { (bin[k + 1] as u32) << 8 } else { 0 }
                        | if k + 2 < nb { bin[k + 2] as u32 } else { 0 };
                    let q = [
                        B64[(v >> 18 & 63) as usize],
                        B64[(v >> 12 & 63) as usize],
                        if k + 1 < nb { B64[(v >> 6 & 63) as usize] } else { b'=' },
                        if k + 2 < nb { B64[(v & 63) as usize] } else { b'=' },
                    ];
                    self.cur.cat(&q);
                    k += 3;
                }
                self.cur.putc(b'"');
                if pict_w != 0 {
                    self.cur.puts(&format!(" width=\"{}\"", if pict_w / 15 > 1 { pict_w / 15 } else { 1 }));
                }
                self.cur.putc(b'>');
            }
        }
    }
}

fn rtf_render_html(s: &[u8]) -> Vec<u8> {
    let root = tokenize(s);
    let mut r = R {
        fonts: Vec::new(),
        colors: vec![[0; 3]; 1024],
        color_set: vec![false; 1024],
        cp: 1252,
        out: Sb::default(),
        out_n: 0,
        cur: Sb::default(),
        trows: Sb::default(),
        row_active: false,
        cells: Vec::new(),
        href: None,
        hi: 0,
    };
    let top: &[Tok] = match root.first() {
        Some(Tok::Group(g)) => g,
        _ => &root,
    };
    r.prescan(top);
    let st = Style::reset();
    let cp = r.cp;
    r.walk(top, st, 0, false, 1, cp);
    if r.cur.len() != 0 {
        r.end_par(&st);
    }
    r.flush_table();
    let mut res = Sb::default();
    res.puts("<html><head><meta charset=\"utf-8\"></head><body style=\"font-family:sans-serif;font-size:10pt\">");
    let body = r.out.take();
    res.cat(&body);
    res.puts("</body></html>");
    res.take()
}

fn to_string(v: Vec<u8>) -> String {
    match String::from_utf8(v) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
}

/// RTF to a complete HTML page (RTF that encapsulates HTML is de-encapsulated).
pub fn rtf_to_html(rtf: &[u8]) -> Result<String> {
    Ok(to_string(rtf_to_html_bytes(rtf)))
}

pub(crate) fn rtf_to_html_bytes(rtf: &[u8]) -> Vec<u8> {
    if has_fromhtml(rtf) {
        rtf_plain(rtf).0
    } else {
        rtf_render_html(rtf)
    }
}

/// RTF to plain text (encapsulated HTML is stripped like an HTML body).
pub fn rtf_to_text(rtf: &[u8]) -> Result<String> {
    Ok(to_string(rtf_to_text_bytes(rtf)))
}

pub(crate) fn rtf_to_text_bytes(rtf: &[u8]) -> Vec<u8> {
    let (res, fh) = rtf_plain(rtf);
    if fh {
        html_to_text_bytes(&res)
    } else {
        res
    }
}

/// HTML to plain text: script / style dropped, tags become a space, entities decoded.
pub fn html_to_text(html: &[u8]) -> Result<String> {
    Ok(to_string(html_to_text_bytes(html)))
}

#[allow(dead_code)]
pub(crate) fn html_to_text_raw(html: &[u8]) -> Vec<u8> {
    html_to_text_bytes(html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_text() {
        assert_eq!(html_to_text(b"<p>a&amp;b &eacute &#233;</p><script>x</script>").unwrap(), " a&b \u{e9} \u{e9}  ");
    }

    #[test]
    fn rtf_basic() {
        let h = rtf_to_html(b"{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}\\f0\\b Hello\\b0  world\\par}").unwrap();
        assert!(h.contains("<b>Hello</b>"), "{h}");
        assert_eq!(rtf_to_text(b"{\\rtf1 Hi\\par there}").unwrap(), "Hi\nthere");
    }
}
