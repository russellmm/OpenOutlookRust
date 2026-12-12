//! Pure-Rust Linux dictionary backend reading standard system Hunspell / wordlist files
//! (`/usr/share/hunspell/*.dic` or `/usr/share/dict/words`) with zero C/FFI dependencies.

#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use crate::SpellBackend;

pub struct LinuxDictBackend {
    words_lower: HashSet<String>,
    words_list: Vec<String>,
    language: String,
}

fn candidate_dict_paths() -> Vec<(String, PathBuf)> {
    let mut langs = Vec::new();
    if let Ok(lang) = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")) {
        let clean = lang.split('.').next().unwrap_or("").trim().to_string();
        if !clean.is_empty() && clean != "C" && clean != "POSIX" {
            langs.push(clean);
        }
    }
    for fallback in ["en_US", "en_GB", "en"] {
        if !langs.iter().any(|l| l == fallback) {
            langs.push(fallback.to_string());
        }
    }

    let mut paths = Vec::new();
    let dirs = ["/usr/share/hunspell", "/usr/share/myspell/dicts"];
    for lang in &langs {
        for dir in &dirs {
            paths.push((
                lang.replace('_', "-"),
                PathBuf::from(dir).join(format!("{lang}.dic")),
            ));
        }
    }
    paths.push(("en-US".to_string(), PathBuf::from("/usr/share/dict/words")));
    paths
}

impl LinuxDictBackend {
    pub fn open() -> Option<Self> {
        for (lang, path) in candidate_dict_paths() {
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let is_hunspell_dic = path.extension().and_then(|e| e.to_str()) == Some("dic");
            let mut words_lower = HashSet::new();
            let mut words_list = Vec::new();
            for (i, line) in raw.lines().enumerate() {
                if is_hunspell_dic && i == 0 && line.trim().chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                let base = line.split('/').next().unwrap_or("").trim();
                if base.is_empty() || base.starts_with('#') {
                    continue;
                }
                let lower = base.to_lowercase();
                if words_lower.insert(lower) {
                    words_list.push(base.to_string());
                }
            }
            if !words_lower.is_empty() {
                return Some(Self {
                    words_lower,
                    words_list,
                    language: lang,
                });
            }
        }
        None
    }

    fn contains_with_common_inflection(&self, lower: &str) -> bool {
        if self.words_lower.contains(lower) {
            return true;
        }
        // Lightweight English suffix normalization for base Hunspell `.dic` stems.
        for suffix in ["'s", "’s", "s", "es", "ed", "ing", "er", "est", "ly"] {
            if let Some(stem) = lower.strip_suffix(suffix) {
                if stem.len() >= 2 && self.words_lower.contains(stem) {
                    return true;
                }
                if (suffix == "ed" || suffix == "ing" || suffix == "er" || suffix == "est")
                    && stem.len() >= 2
                {
                    let with_e = format!("{stem}e");
                    if self.words_lower.contains(&with_e) {
                        return true;
                    }
                }
                if suffix == "es" || suffix == "ed" {
                    if let Some(y_stem) = stem.strip_suffix('i') {
                        let with_y = format!("{y_stem}y");
                        if self.words_lower.contains(&with_y) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

impl SpellBackend for LinuxDictBackend {
    fn language(&self) -> &str {
        &self.language
    }

    fn is_available(&self) -> bool {
        true
    }

    fn is_correct(&self, word: &str) -> bool {
        let lower = word.to_lowercase();
        self.contains_with_common_inflection(&lower)
    }

    fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        crate::suggest_by_edit_distance(word, &self.words_list, max)
    }
}
