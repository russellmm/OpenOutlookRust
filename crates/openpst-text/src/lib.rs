//! Text helpers for the PST engine (`openpst-rs`).
//!
//! * [`fold_char`] / [`fold_str`]: search folding, `casefold(strip_combining(NFKD(c)))`, so that searches ignore case
//!   and accents. Computed on demand with `unicode-normalization` and `caseless`.
//! * [`html_entity`]: the HTML5 named character references (used when HTML becomes plain text), read from
//!   `markup5ever`'s WHATWG entity map, which the HTML sanitizer already depends on.
//!
//! These replace two tables (`op_foldtab.inc`, `op_htmlent.inc`) that the original C engine generates with Python.

use std::collections::HashMap;
use std::sync::OnceLock;

use caseless::Caseless;
use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::UnicodeNormalization;

/// Precomposed Hangul syllables are left alone (NFKD would split them into jamo).
const HANGUL_SYLLABLES: std::ops::RangeInclusive<u32> = 0xAC00..=0xD7A3;

/// Search folding of one character: NFKD, drop combining marks (canonical combining class != 0), then full Unicode
/// case folding. ASCII is only lower-cased. Calls `emit` for each output character (none for a lone combining mark)
/// and returns `false`, without calling `emit`, when the character folds to itself.
pub fn fold_char(c: char, mut emit: impl FnMut(char)) -> bool {
    if c.is_ascii() {
        if c.is_ascii_uppercase() {
            emit(c.to_ascii_lowercase());
            return true;
        }
        return false;
    }
    if HANGUL_SYLLABLES.contains(&(c as u32)) {
        return false;
    }
    let mut folded = std::iter::once(c)
        .nfkd()
        .filter(|&x| canonical_combining_class(x) == 0)
        .default_case_fold();
    // Folds to itself when the output is exactly `c`.
    let first = folded.next();
    let second = folded.next();
    if first == Some(c) && second.is_none() {
        return false;
    }
    first
        .into_iter()
        .chain(second)
        .chain(folded)
        .for_each(&mut emit);
    true
}

/// Folds a whole string the way the PST search does.
pub fn fold_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if !fold_char(c, |x| out.push(x)) {
            out.push(c);
        }
    }
    out
}

struct Entity {
    value: String,
    legacy: bool,
}

fn entities() -> &'static HashMap<&'static str, Entity> {
    static MAP: OnceLock<HashMap<&'static str, Entity>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map: HashMap<&'static str, Entity> = HashMap::new();
        for (&key, &(cp1, cp2)) in markup5ever::data::NAMED_ENTITIES.entries() {
            // markup5ever also lists every prefix of every name (mapped to (0, 0)) for its tokenizer; skip those.
            if cp1 == 0 {
                continue;
            }
            let value: String = [cp1, cp2]
                .into_iter()
                .filter(|&cp| cp != 0)
                .filter_map(char::from_u32)
                .collect();
            let legacy = !key.ends_with(';');
            let name = key.strip_suffix(';').unwrap_or(key);
            let entry = map.entry(name).or_insert_with(|| Entity {
                value,
                legacy: false,
            });
            entry.legacy |= legacy;
        }
        map
    })
}

/// Looks up an HTML5 named character reference by name (without `&` and `;`). Returns its UTF-8 value and whether
/// the name is also valid without the closing `;` (the old "legacy" entities such as `&copy`).
pub fn html_entity(name: &str) -> Option<(&'static str, bool)> {
    entities()
        .get(name)
        .map(|e| (e.value.as_str(), e.legacy))
}

/// Number of entity names known (2,125 for the WHATWG list).
pub fn html_entity_count() -> usize {
    entities().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_case_and_accents() {
        assert_eq!(fold_str("Résumé"), "resume");
        assert_eq!(fold_str("RÉSUMÉ"), "resume");
        assert_eq!(fold_str("ｒｅｓｕｍｅ"), "resume");
        assert_eq!(fold_str("Straße"), "strasse");
        assert_eq!(fold_str("ﬁle ①"), "file 1");
        assert_eq!(fold_str("한국어"), "한국어");
        assert_eq!(fold_str("e\u{301}"), "e");
    }

    #[test]
    fn entities_lookup() {
        assert_eq!(html_entity("eacute"), Some(("é", true)));
        assert_eq!(html_entity("mdash"), Some(("\u{2014}", false)));
        assert_eq!(html_entity("amp"), Some(("&", true)));
        assert_eq!(
            html_entity("NotEqualTilde"),
            Some(("\u{2242}\u{338}", false))
        );
        assert_eq!(html_entity("notanentity"), None);
        assert_eq!(html_entity_count(), 2125);
        assert_eq!(html_entity("copy"), Some(("©", true)));
    }
}
