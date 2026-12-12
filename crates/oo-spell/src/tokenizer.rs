//! Unicode-aware email text tokenizer with exact UTF-16 code-unit offsets and Outlook proofing filters.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordToken<'a> {
    pub word: &'a str,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_utf16: u32,
    pub end_utf16: u32,
    /// True when only horizontal whitespace separates this token from the previous token.
    pub preceded_only_by_whitespace: bool,
}

fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}')
}

fn is_word_interior(c: char) -> bool {
    c.is_alphanumeric() || is_apostrophe(c) || c == '-'
}

/// Returns true if the non-whitespace chunk looks like a URL, email address, or file path.
pub fn is_internet_or_file_address(chunk: &str) -> bool {
    let trimmed = chunk.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | ',' | ';' | ':' | '.' | '!' | '?'
        )
    });
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ftp://")
        || lower.starts_with("mailto:")
        || lower.starts_with("www.")
        || lower.starts_with("file://")
    {
        return true;
    }
    // Email address: local@domain.tld
    if let Some(at) = trimmed.find('@') {
        let local = &trimmed[..at];
        let domain = &trimmed[at + 1..];
        if !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') {
            return true;
        }
    }
    // Windows drive path (C:\...) or UNC path (\\server\share)
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if trimmed.starts_with("\\\\") && trimmed.len() >= 4 {
        return true;
    }
    // Unix path (/usr/local/bin)
    if trimmed.starts_with('/') && trimmed.len() >= 3 && trimmed[1..].contains('/') {
        return true;
    }
    // Bare domain like example.com/path or sub.domain.org
    if trimmed.contains('/') && trimmed.contains('.') {
        let before_slash = trimmed.split('/').next().unwrap_or("");
        if before_slash.contains('.') && !before_slash.starts_with('.') && !before_slash.ends_with('.') {
            return true;
        }
    }
    false
}

/// Returns true if a word has at least 2 alphabetic characters and every alphabetic character is uppercase.
pub fn is_all_uppercase(word: &str) -> bool {
    let mut alpha = 0usize;
    for c in word.chars() {
        if c.is_alphabetic() {
            if !c.is_uppercase() {
                return false;
            }
            alpha += 1;
        }
    }
    alpha >= 2
}

/// Returns true if the token contains any digit.
pub fn contains_number(word: &str) -> bool {
    word.chars().any(|c| c.is_numeric())
}

/// Tokenizes `text` into words with exact UTF-16 offsets, optionally skipping internet/file addresses.
pub fn tokenize_words(text: &str, ignore_internet_addresses: bool) -> Vec<WordToken<'_>> {
    let mut out = Vec::new();
    let mut byte_idx = 0usize;
    let mut utf16_idx = 0u32;
    let mut last_end_byte: Option<usize> = None;

    while byte_idx < text.len() {
        // Advance over whitespace.
        let ws_start = byte_idx;
        while byte_idx < text.len() {
            let ch = text[byte_idx..].chars().next().unwrap();
            if !ch.is_whitespace() {
                break;
            }
            byte_idx += ch.len_utf8();
            utf16_idx += ch.len_utf16() as u32;
        }
        let had_ws = byte_idx > ws_start;
        if byte_idx >= text.len() {
            break;
        }

        // Capture the full whitespace-delimited chunk so URLs/emails/paths can be skipped intact.
        let chunk_start = byte_idx;
        let chunk_utf16_start = utf16_idx;
        while byte_idx < text.len() {
            let ch = text[byte_idx..].chars().next().unwrap();
            if ch.is_whitespace() {
                break;
            }
            byte_idx += ch.len_utf8();
            utf16_idx += ch.len_utf16() as u32;
        }
        let chunk = &text[chunk_start..byte_idx];
        if ignore_internet_addresses && is_internet_or_file_address(chunk) {
            last_end_byte = None;
            continue;
        }

        // Scan word spans inside `chunk`.
        let mut inner_b = 0usize;
        let mut inner_u16 = chunk_utf16_start;
        let mut first_in_chunk = true;
        while inner_b < chunk.len() {
            let ch = chunk[inner_b..].chars().next().unwrap();
            if !ch.is_alphanumeric() {
                inner_b += ch.len_utf8();
                inner_u16 += ch.len_utf16() as u32;
                first_in_chunk = false;
                continue;
            }
            let tok_start_b = inner_b;
            let tok_start_u16 = inner_u16;
            while inner_b < chunk.len() {
                let c2 = chunk[inner_b..].chars().next().unwrap();
                if !is_word_interior(c2) {
                    break;
                }
                inner_b += c2.len_utf8();
                inner_u16 += c2.len_utf16() as u32;
            }
            let mut tok_end_b = inner_b;
            let mut tok_end_u16 = inner_u16;
            // Strip trailing apostrophes or hyphens (e.g. "word-" or "rock'").
            while tok_end_b > tok_start_b {
                let last_ch = chunk[tok_start_b..tok_end_b].chars().next_back().unwrap();
                if is_apostrophe(last_ch) || last_ch == '-' {
                    tok_end_b -= last_ch.len_utf8();
                    tok_end_u16 -= last_ch.len_utf16() as u32;
                } else {
                    break;
                }
            }
            let word = &chunk[tok_start_b..tok_end_b];
            if word.chars().any(|c| c.is_alphabetic()) {
                let abs_start = chunk_start + tok_start_b;
                let abs_end = chunk_start + tok_end_b;
                let preceded_only_by_whitespace = first_in_chunk
                    && had_ws
                    && last_end_byte.is_some_and(|prev_end| {
                        text[prev_end..abs_start]
                            .chars()
                            .all(|c| c == ' ' || c == '\t' || c == '\u{00A0}')
                    });
                out.push(WordToken {
                    word,
                    start_byte: abs_start,
                    end_byte: abs_end,
                    start_utf16: tok_start_u16,
                    end_utf16: tok_end_u16,
                    preceded_only_by_whitespace,
                });
                last_end_byte = Some(abs_end);
            } else {
                last_end_byte = None;
            }
            first_in_chunk = false;
        }
    }

    out
}

/// Builds a short human-readable context snippet centered around `start_byte..end_byte`.
pub fn build_context_snippet(text: &str, start_byte: usize, end_byte: usize) -> String {
    let mut lo = start_byte.saturating_sub(28);
    while lo > 0 && !text.is_char_boundary(lo) {
        lo -= 1;
    }
    let mut hi = (end_byte + 28).min(text.len());
    while hi < text.len() && !text.is_char_boundary(hi) {
        hi += 1;
    }
    let mut snippet = String::new();
    if lo > 0 {
        snippet.push('…');
    }
    snippet.push_str(text[lo..hi].trim());
    if hi < text.len() {
        snippet.push('…');
    }
    snippet
}
