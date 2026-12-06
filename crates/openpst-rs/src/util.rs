//! CRC, text conversion, case folding, compressed RTF and time helpers (port of op_util.c).

use std::cmp::Ordering;
use std::sync::OnceLock;

use crate::error::{bail, Result};

#[inline]
pub(crate) fn u16le(p: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([p[at], p[at + 1]])
}
#[inline]
pub(crate) fn u32le(p: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
}
#[inline]
pub(crate) fn u64le(p: &[u8], at: usize) -> u64 {
    u32le(p, at) as u64 | ((u32le(p, at + 4) as u64) << 32)
}
#[inline]
pub(crate) fn wr16(p: &mut [u8], at: usize, v: u16) {
    p[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
#[inline]
pub(crate) fn wr32(p: &mut [u8], at: usize, v: u32) {
    p[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
#[inline]
pub(crate) fn wr64(p: &mut [u8], at: usize, v: u64) {
    p[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// MS-PST 5.3: reflected CRC-32, polynomial 0xEDB88320, no inversion.
pub fn crc(p: &[u8]) -> u32 {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut crc = 0u32;
    for &b in p {
        crc = t[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc
}

#[inline]
fn push_cp(out: &mut String, cp: u32) {
    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
}

/// UTF-16LE to UTF-8; unpaired surrogates become U+FFFD; an odd last byte is ignored.
pub fn utf16_to_utf8(s: &[u8]) -> String {
    let n = s.len() / 2;
    let mut out = String::with_capacity(n);
    let mut i = 0;
    while i < n {
        let mut c = u16le(s, 2 * i) as u32;
        if (0xD800..0xDC00).contains(&c) {
            if i + 1 < n {
                let d = u16le(s, 2 * (i + 1)) as u32;
                if (0xDC00..0xE000).contains(&d) {
                    c = 0x10000 + ((c - 0xD800) << 10) + (d - 0xDC00);
                    i += 1;
                } else {
                    c = 0xFFFD;
                }
            } else {
                c = 0xFFFD;
            }
        } else if (0xDC00..0xE000).contains(&c) {
            c = 0xFFFD;
        }
        push_cp(&mut out, c);
        i += 1;
    }
    out
}

const CP1252_HI: [u16; 32] = [
    0x20AC, 0xFFFD, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0xFFFD, 0x017D, 0xFFFD,
    0xFFFD, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0xFFFD, 0x017E, 0x0178,
];

/// Copies UTF-8, replacing each invalid byte by U+FFFD (the C engine's rule: one U+FFFD per bad lead byte).
pub(crate) fn utf8_sanitize(s: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let n = s.len();
    while i < n {
        let c = s[i];
        if c < 0x80 {
            out.push(c as char);
            i += 1;
            continue;
        }
        let len = match c {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 0,
        };
        let mut cp = 0u32;
        let mut ok = len != 0 && i + len <= n;
        if ok {
            cp = match len {
                2 => (c & 0x1F) as u32,
                3 => (c & 0x0F) as u32,
                _ => (c & 0x07) as u32,
            };
            for k in 1..len {
                if s[i + k] & 0xC0 != 0x80 {
                    ok = false;
                    break;
                }
                cp = (cp << 6) | (s[i + k] & 0x3F) as u32;
            }
            if ok && ((len == 3 && cp < 0x800) || (len == 4 && !(0x10000..=0x10FFFF).contains(&cp)) || (0xD800..0xE000).contains(&cp)) {
                ok = false;
            }
        }
        if ok {
            push_cp(&mut out, cp);
            i += len;
        } else {
            out.push('\u{FFFD}');
            i += 1;
        }
    }
    out
}

/// 8-bit text in code page `cp` to UTF-8.
pub fn ansi_to_utf8(s: &[u8], cp: u32) -> String {
    if cp == 65001 {
        return utf8_sanitize(s);
    }
    if matches!(cp, 0 | 1252 | 28591 | 20105 | 20127 | 819) {
        let mut out = String::with_capacity(s.len());
        for &b in s {
            let mut c = b as u32;
            if c >= 0x80 {
                if cp == 20127 {
                    c = 0xFFFD;
                } else if (cp == 0 || cp == 1252) && c < 0xA0 {
                    c = CP1252_HI[(c - 0x80) as usize] as u32;
                }
            }
            push_cp(&mut out, c);
        }
        return out;
    }
    match crate::platform::os_ansi_to_utf8(s, cp) {
        Some(r) => r,
        None => ansi_to_utf8(s, 1252),
    }
}

/// Simple case folding (Latin, Greek, Cyrillic), as the C engine's op_lower.
pub fn lower(c: u32) -> u32 {
    if c < 0x80 {
        return if (b'A' as u32..=b'Z' as u32).contains(&c) { c + 32 } else { c };
    }
    if (0xC0..=0xDE).contains(&c) && c != 0xD7 {
        return c + 32;
    }
    if (0x100..=0x137).contains(&c) {
        return if c & 1 != 0 { c } else { c + 1 };
    }
    if (0x139..=0x148).contains(&c) {
        return if c & 1 != 0 { c + 1 } else { c };
    }
    if (0x14A..=0x177).contains(&c) {
        return if c & 1 != 0 { c } else { c + 1 };
    }
    if c == 0x178 {
        return 0xFF;
    }
    if (0x179..=0x17E).contains(&c) {
        return if c & 1 != 0 { c + 1 } else { c };
    }
    if (0x391..=0x3A9).contains(&c) && c != 0x3A2 {
        return c + 32;
    }
    if (0x410..=0x42F).contains(&c) {
        return c + 32;
    }
    if (0x400..=0x40F).contains(&c) {
        return c + 80;
    }
    c
}

/// Case-insensitive comparison with [`lower`], the order the C engine sorts folder names in.
pub fn stricmp_utf8(a: &str, b: &str) -> Ordering {
    let mut x = a.chars();
    let mut y = b.chars();
    loop {
        match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (Some(c), Some(d)) => {
                let (c, d) = (lower(c as u32), lower(d as u32));
                if c != d {
                    return c.cmp(&d);
                }
            }
        }
    }
}

/// ASCII case-insensitive prefix test against a lower-case literal.
pub(crate) fn ci_prefix(s: &[u8], lit_lower: &[u8]) -> bool {
    s.len() >= lit_lower.len() && s.iter().zip(lit_lower).all(|(a, b)| a.to_ascii_lowercase() == *b)
}

/// The specified initial dictionary (207 bytes, the last three zero) of compressed RTF (MS-OXRTFCP).
const LZ_INIT: &[u8] = b"{\\rtf1\\ansi\\mac\\deff0\\deftab720{\\fonttbl;}{\\f0\\fnil \\froman \\fswiss \\fmodern \\fscript \\fdecor MS Sans SerifSymbolArialTimes New RomanCourier{\\colortbl\\red0\\green0\\blue0\r\n\\par \\pard\\plain\\f0\\fs20\\b\\i\\ul\\tx";

/// Compressed RTF ("LZFu" / "MELA") to bytes.
pub fn lzfu(input: &[u8]) -> Result<Vec<u8>> {
    let n = input.len();
    if n < 16 {
        return Ok(Vec::new());
    }
    let csize = u32le(input, 0) as usize;
    let rsize = u32le(input, 4);
    let magic = u32le(input, 8);
    if magic == 0x414C_454D {
        let len = (rsize as usize).min(n - 16);
        return Ok(input[16..16 + len].to_vec());
    }
    if magic != 0x7546_5A4C {
        bail!(Format, "bad compressed RTF signature");
    }
    if rsize > (512u32 << 20) {
        bail!(Format, "compressed RTF too large");
    }
    let mut o = Vec::with_capacity(rsize as usize + 64);
    let mut d = [0u8; 4096];
    d[..LZ_INIT.len()].copy_from_slice(LZ_INIT); // 204 bytes; the last three of the 207 stay zero
    let mut wp = 207usize;
    let mut p = 16usize;
    let end = (csize + 4).min(n);
    let mut done = false;
    while p < end && !done {
        let ctl = input[p];
        p += 1;
        for bit in 0..8 {
            if ctl & (1 << bit) != 0 {
                if p + 2 > n {
                    done = true;
                    break;
                }
                let hi = input[p] as usize;
                let lo = input[p + 1] as usize;
                p += 2;
                let mut off = (hi << 4) | (lo >> 4);
                let ln = (lo & 0xF) + 2;
                if off == wp {
                    done = true;
                    break;
                }
                for _ in 0..ln {
                    let c = d[off];
                    o.push(c);
                    d[wp] = c;
                    wp = (wp + 1) & 4095;
                    off = (off + 1) & 4095;
                }
            } else {
                if p >= end {
                    break;
                }
                let c = input[p];
                p += 1;
                o.push(c);
                d[wp] = c;
                wp = (wp + 1) & 4095;
            }
        }
    }
    Ok(o)
}

/// FILETIME (100 ns ticks since 1601) to Unix seconds; 0 stays 0.
pub fn filetime_to_unix(ft: i64) -> i64 {
    if ft == 0 {
        return 0;
    }
    ft.div_euclid(10_000_000) - 11_644_473_600
}

/// FILETIME to "YYYY-MM-DDTHH:MM:SSZ"; None for 0.
pub fn filetime_to_iso(ft: i64) -> Option<String> {
    if ft == 0 {
        return None;
    }
    let t = filetime_to_unix(ft);
    let mut days = t.div_euclid(86400);
    let sod = t - days * 86400;
    days += 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    Some(format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y as i32, m as i32, d as i32, (sod / 3600) as i32, (sod % 3600 / 60) as i32, (sod % 60) as i32))
}

/// A path as UTF-8 text (the engine works on `&str` paths, like the C engine's `const char *`).
pub(crate) fn path_str(p: &std::path::Path) -> crate::Result<&str> {
    p.to_str().ok_or_else(|| crate::Error::new(crate::Kind::Arg, format!("path is not valid UTF-8: {}", p.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_time() {
        assert_eq!(crc(b""), 0);
        assert_eq!(filetime_to_iso(132_000_000_000_000_000).as_deref(), Some("2019-04-17T18:40:00Z"));
        assert_eq!(filetime_to_unix(116_444_736_000_000_000), 0);
    }

    #[test]
    fn text() {
        assert_eq!(utf16_to_utf8(&[0x41, 0, 0x00, 0xD8]), "A\u{FFFD}");
        assert_eq!(ansi_to_utf8(&[0x80, 0x41], 1252), "\u{20AC}A");
        assert_eq!(utf8_sanitize(&[0xC3, 0xA9, 0xFF]), "é\u{FFFD}");
        assert_eq!(stricmp_utf8("Inbox", "INBOX"), Ordering::Equal);
        assert_eq!(stricmp_utf8("a", "B"), Ordering::Less);
    }
}
