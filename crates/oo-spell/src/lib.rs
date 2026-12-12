//! Offline spell checking engine, tokenizer, and custom dictionary for OpenOutlookRust.

pub mod backend_noop;
pub mod custom_dict;
pub mod tokenizer;

#[cfg(target_os = "linux")]
mod backend_linux;
#[cfg(target_os = "windows")]
mod backend_win;

use std::collections::HashMap;

use oo_domain::OutlookOptions;
use oo_ipc::{SpellCheckResult, SpellIssue, SpellIssueKind, SpellTextSegment};

pub use backend_noop::{MemorySpellBackend, NoopSpellBackend};
pub use custom_dict::CustomDictionary;

const MAX_SUGGESTIONS: usize = 8;

/// Proofing rule toggles derived from [`OutlookOptions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellCheckOptions {
    pub ignore_uppercase: bool,
    pub ignore_numbers: bool,
    pub ignore_internet_addresses: bool,
    pub flag_repeated_words: bool,
    pub main_dictionary_only: bool,
}

impl Default for SpellCheckOptions {
    fn default() -> Self {
        Self {
            ignore_uppercase: true,
            ignore_numbers: true,
            ignore_internet_addresses: true,
            flag_repeated_words: true,
            main_dictionary_only: false,
        }
    }
}

impl From<&OutlookOptions> for SpellCheckOptions {
    fn from(o: &OutlookOptions) -> Self {
        Self {
            ignore_uppercase: o.spell_ignore_uppercase,
            ignore_numbers: o.spell_ignore_numbers,
            ignore_internet_addresses: o.spell_ignore_internet_addresses,
            flag_repeated_words: o.spell_flag_repeated_words,
            main_dictionary_only: o.spell_main_dictionary_only,
        }
    }
}

/// Platform spell-checker backend abstraction.
pub trait SpellBackend {
    fn language(&self) -> &str;
    fn is_available(&self) -> bool;
    fn is_correct(&self, word: &str) -> bool;
    fn suggest(&self, word: &str, max: usize) -> Vec<String>;
}

/// Checks `segments` using the platform's native offline spell checker (Windows `ISpellChecker`,
/// Linux system dictionary, or graceful fallback when no OS dictionary is installed).
pub fn check_segments_system(
    segments: &[SpellTextSegment],
    opts: &SpellCheckOptions,
    custom_dict: &CustomDictionary,
) -> SpellCheckResult {
    #[cfg(target_os = "windows")]
    {
        if let Some(session) = backend_win::WindowsSpellSession::open() {
            return check_segments_with_backend(segments, opts, custom_dict, &session);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(backend) = backend_linux::LinuxDictBackend::open() {
            return check_segments_with_backend(segments, opts, custom_dict, &backend);
        }
    }
    let noop = NoopSpellBackend;
    check_segments_with_backend(segments, opts, custom_dict, &noop)
}

fn is_word_accepted(
    word: &str,
    opts: &SpellCheckOptions,
    custom_dict: &CustomDictionary,
    backend: &dyn SpellBackend,
    cache: &mut HashMap<String, bool>,
) -> bool {
    if !opts.main_dictionary_only && custom_dict.contains(word) {
        return true;
    }
    if let Some(&cached) = cache.get(word) {
        return cached;
    }
    let mut ok = backend.is_correct(word);
    // For hyphenated compounds (e.g. "well-known"), accept if every hyphenated piece is valid.
    if !ok && word.contains('-') {
        let parts: Vec<&str> = word.split('-').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2
            && parts.iter().all(|part| {
                (!opts.main_dictionary_only && custom_dict.contains(part))
                    || (opts.ignore_uppercase && tokenizer::is_all_uppercase(part))
                    || (opts.ignore_numbers && tokenizer::contains_number(part))
                    || backend.is_correct(part)
            })
        {
            ok = true;
        }
    }
    cache.insert(word.to_string(), ok);
    ok
}

/// Runs tokenization, Outlook proofing filters, repeated-word detection, custom dictionary lookup,
/// and dictionary checking across all `segments`.
pub fn check_segments_with_backend(
    segments: &[SpellTextSegment],
    opts: &SpellCheckOptions,
    custom_dict: &CustomDictionary,
    backend: &dyn SpellBackend,
) -> SpellCheckResult {
    let mut issues = Vec::new();
    let mut correctness_cache: HashMap<String, bool> = HashMap::new();
    let mut suggestions_cache: HashMap<String, Vec<String>> = HashMap::new();
    let dict_available = backend.is_available();

    for seg in segments {
        if seg.text.trim().is_empty() {
            continue;
        }
        let tokens = tokenizer::tokenize_words(&seg.text, opts.ignore_internet_addresses);
        let mut prev_lower: Option<String> = None;

        for tok in tokens {
            let cur_lower = tok.word.to_lowercase();

            // 1. Repeated word check (independent of dictionary availability).
            if opts.flag_repeated_words
                && tok.preceded_only_by_whitespace
                && prev_lower.as_deref() == Some(cur_lower.as_str())
            {
                issues.push(SpellIssue {
                    segment_id: seg.segment_id,
                    field: seg.field.clone(),
                    kind: SpellIssueKind::RepeatedWord,
                    word: tok.word.to_string(),
                    start_utf16: tok.start_utf16,
                    end_utf16: tok.end_utf16,
                    context: tokenizer::build_context_snippet(
                        &seg.text,
                        tok.start_byte,
                        tok.end_byte,
                    ),
                    suggestions: Vec::new(),
                });
                prev_lower = Some(cur_lower);
                continue;
            }
            prev_lower = Some(cur_lower);

            if !dict_available {
                continue;
            }

            // 2. Outlook ignore filters.
            if opts.ignore_numbers && tokenizer::contains_number(tok.word) {
                continue;
            }
            if opts.ignore_uppercase && tokenizer::is_all_uppercase(tok.word) {
                continue;
            }
            // Single alphabetic characters ("a", "I") are never useful to flag in email prose.
            if tok.word.chars().count() <= 1 {
                continue;
            }

            if !is_word_accepted(tok.word, opts, custom_dict, backend, &mut correctness_cache) {
                let suggestions = suggestions_cache
                    .entry(tok.word.to_string())
                    .or_insert_with(|| {
                        let mut sugs = backend.suggest(tok.word, MAX_SUGGESTIONS);
                        if !opts.main_dictionary_only && !custom_dict.is_empty() {
                            let custom_sugs =
                                suggest_by_edit_distance(tok.word, &custom_dict.words(), 3);
                            for s in custom_sugs {
                                if sugs.len() < MAX_SUGGESTIONS && !sugs.iter().any(|x| x == &s) {
                                    sugs.push(s);
                                }
                            }
                        }
                        sugs
                    })
                    .clone();

                issues.push(SpellIssue {
                    segment_id: seg.segment_id,
                    field: seg.field.clone(),
                    kind: SpellIssueKind::Misspelling,
                    word: tok.word.to_string(),
                    start_utf16: tok.start_utf16,
                    end_utf16: tok.end_utf16,
                    context: tokenizer::build_context_snippet(
                        &seg.text,
                        tok.start_byte,
                        tok.end_byte,
                    ),
                    suggestions,
                });
            }
        }
    }

    SpellCheckResult {
        issues,
        dictionary_available: dict_available,
        language: backend.language().to_string(),
    }
}

/// Damerau-Levenshtein distance (handles adjacent transpositions like `teh` -> `the`).
pub(crate) fn damerau_levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let n = a.len();
    let m = b.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in dp.iter_mut().enumerate().take(n + 1) {
        row[0] = i;
    }
    for (j, cell) in dp[0].iter_mut().enumerate().take(m + 1) {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut val = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                val = val.min(dp[i - 2][j - 2] + 1);
            }
            dp[i][j] = val;
        }
    }
    dp[n][m]
}

/// Ranks candidate dictionary words within edit distance <= 2 (used by Linux & memory backends).
pub(crate) fn suggest_by_edit_distance(word: &str, dict: &[String], max: usize) -> Vec<String> {
    if max == 0 || word.is_empty() {
        return Vec::new();
    }
    let lower = word.to_lowercase();
    let wlen = lower.chars().count();
    let max_dist = if wlen <= 4 { 1 } else { 2 };
    let first_char = lower.chars().next();

    let mut scored: Vec<(usize, bool, String)> = Vec::new();
    for cand in dict {
        let clen = cand.chars().count();
        if clen.abs_diff(wlen) > max_dist {
            continue;
        }
        let cand_lower = cand.to_lowercase();
        let dist = damerau_levenshtein(&lower, &cand_lower);
        if dist > 0 && dist <= max_dist {
            let same_first = cand_lower.chars().next() == first_char;
            scored.push((dist, !same_first, cand.clone()));
        }
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    scored.into_iter().take(max).map(|(_, _, w)| w).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_dict() -> MemorySpellBackend {
        MemorySpellBackend::new(
            [
                "hello", "world", "spell", "check", "the", "quick", "brown", "fox", "don't",
                "forget", "well", "known", "please", "review", "budget", "meeting", "tomorrow",
            ],
            "en-US",
        )
    }

    #[test]
    fn flags_misspellings_repeated_words_and_honors_filters() {
        let backend = mem_dict();
        let custom = CustomDictionary::default();
        let opts = SpellCheckOptions::default();

        let segs = vec![
            SpellTextSegment {
                segment_id: 0,
                field: "subject".into(),
                text: "spell checkk Q4 NASA https://example.org/foo carol@example.org C:\\mail\\a.pst".into(),
            },
            SpellTextSegment {
                segment_id: 1,
                field: "body".into(),
                text: "Hello world, don't forget the the well-known budget!".into(),
            },
        ];

        let res = check_segments_with_backend(&segs, &opts, &custom, &backend);
        assert!(res.dictionary_available);
        assert_eq!(res.language, "en-US");
        assert_eq!(res.issues.len(), 2, "issues: {:?}", res.issues);

        assert_eq!(res.issues[0].kind, SpellIssueKind::Misspelling);
        assert_eq!(res.issues[0].word, "checkk");
        assert_eq!(res.issues[0].start_utf16, 6);
        assert_eq!(res.issues[0].end_utf16, 12);
        assert!(res.issues[0].suggestions.iter().any(|s| s == "check"));

        assert_eq!(res.issues[1].kind, SpellIssueKind::RepeatedWord);
        assert_eq!(res.issues[1].word, "the");
    }

    #[test]
    fn utf16_offsets_are_exact_after_emoji() {
        let backend = mem_dict();
        let custom = CustomDictionary::default();
        let opts = SpellCheckOptions::default();

        // "🎉 " is 2 UTF-16 code units for the surrogate-pair emoji + 1 for space = 3!
        let text = "🎉 checkk";
        let segs = vec![SpellTextSegment {
            segment_id: 0,
            field: "body".into(),
            text: text.into(),
        }];
        let res = check_segments_with_backend(&segs, &opts, &custom, &backend);
        assert_eq!(res.issues.len(), 1);
        assert_eq!(res.issues[0].start_utf16, 3);
        assert_eq!(res.issues[0].end_utf16, 9);
        let u16s: Vec<u16> = text.encode_utf16().collect();
        let slice = String::from_utf16(&u16s[res.issues[0].start_utf16 as usize..res.issues[0].end_utf16 as usize]).unwrap();
        assert_eq!(slice, "checkk");
    }

    #[test]
    fn custom_dict_roundtrips_and_honors_main_dict_only() {
        let path = std::env::temp_dir().join(format!("oo-spell-dict-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut dict = CustomDictionary::default();
        assert!(dict.insert("OpenOutlookRust"));
        assert!(!dict.insert("openoutlookrust")); // case-insensitive dedup
        dict.save_atomic(&path).expect("save");

        let loaded = CustomDictionary::load_or_default(&path);
        assert!(loaded.contains("OpenOutlookRust"));
        assert!(loaded.contains("OPENOUTLOOKRUST"));

        let backend = mem_dict();
        let segs = vec![SpellTextSegment {
            segment_id: 0,
            field: "body".into(),
            text: "OpenOutlookRust hello".into(),
        }];

        let mut opts = SpellCheckOptions::default();
        assert!(check_segments_with_backend(&segs, &opts, &loaded, &backend).issues.is_empty());

        opts.main_dictionary_only = true;
        let res = check_segments_with_backend(&segs, &opts, &loaded, &backend);
        assert_eq!(res.issues.len(), 1);
        assert_eq!(res.issues[0].word, "OpenOutlookRust");

        let _ = std::fs::remove_file(&path);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_native_spell_checker_flags_checkk_and_suggests_check() {
        let custom = CustomDictionary::default();
        let opts = SpellCheckOptions::default();
        let segs = vec![SpellTextSegment {
            segment_id: 0,
            field: "subject".into(),
            text: "spell checkk".into(),
        }];
        let res = check_segments_system(&segs, &opts, &custom);
        assert!(res.dictionary_available, "Windows ISpellChecker should be available");
        assert_eq!(res.issues.len(), 1, "issues: {:?}", res.issues);
        assert_eq!(res.issues[0].word, "checkk");
        assert!(
            res.issues[0].suggestions.iter().any(|s| s.eq_ignore_ascii_case("check")),
            "expected 'check' in {:?}",
            res.issues[0].suggestions
        );
    }
}
