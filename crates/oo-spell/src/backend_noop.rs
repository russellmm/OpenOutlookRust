//! Fallback no-op backend and deterministic in-memory dictionary backend for tests.

use std::collections::HashSet;

use crate::{SpellBackend, suggest_by_edit_distance};

pub struct NoopSpellBackend;

impl SpellBackend for NoopSpellBackend {
    fn language(&self) -> &str {
        "unavailable"
    }

    fn is_available(&self) -> bool {
        false
    }

    fn is_correct(&self, _word: &str) -> bool {
        true
    }

    fn suggest(&self, _word: &str, _max: usize) -> Vec<String> {
        Vec::new()
    }
}

/// Deterministic in-memory dictionary backend used by unit & integration tests across all OSes.
pub struct MemorySpellBackend {
    words_lower: HashSet<String>,
    words_list: Vec<String>,
    language: String,
}

impl MemorySpellBackend {
    pub fn new<I, S>(words: I, language: impl Into<String>) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut words_lower = HashSet::new();
        let mut words_list = Vec::new();
        for w in words {
            let trimmed = w.as_ref().trim();
            if !trimmed.is_empty() && words_lower.insert(trimmed.to_lowercase()) {
                words_list.push(trimmed.to_string());
            }
        }
        Self {
            words_lower,
            words_list,
            language: language.into(),
        }
    }
}

impl SpellBackend for MemorySpellBackend {
    fn language(&self) -> &str {
        &self.language
    }

    fn is_available(&self) -> bool {
        true
    }

    fn is_correct(&self, word: &str) -> bool {
        self.words_lower.contains(&word.to_lowercase())
    }

    fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        suggest_by_edit_distance(word, &self.words_list, max)
    }
}
