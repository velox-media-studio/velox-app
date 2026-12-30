//! Sorting and pinyin search helpers shared by movie and show writes.

use pinyin::ToPinyin;
use unicode_normalization::UnicodeNormalization;

/// Removes accents, normalizes full-width forms and lowercases text while
/// preserving word boundaries for sorting.
fn clean_for_sort(input: &str) -> String {
    let decomposed: String = input.nfkd().collect();
    let accent_free: String = decomposed
        .chars()
        .filter(|ch| !('\u{0300}'..='\u{036F}').contains(ch))
        .collect();
    let mut out = String::with_capacity(input.len());
    for ch in accent_free.chars() {
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        };
        for lower in mapped.to_lowercase() {
            out.push(lower);
        }
    }
    out
}

fn strip_leading_article(text: &str) -> &str {
    for article in ["the ", "an ", "a "] {
        if let Some(rest) = text.strip_prefix(article) {
            return rest.trim_start();
        }
    }
    text
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SortFields {
    pub(crate) sort_key: String,
    pub(crate) pinyin_full: String,
    pub(crate) pinyin_initials: String,
}

/// Builds the natural sort key and pinyin search fields for a title.
pub(crate) fn sort_fields(input: &str) -> SortFields {
    let cleaned = clean_for_sort(input);
    let text = strip_leading_article(cleaned.trim());
    let mut fields = SortFields::default();
    let mut chars = text.chars().peekable();
    let mut word_start = true;
    while let Some(ch) = chars.next() {
        if ch.is_ascii_digit() {
            let mut digits = String::new();
            digits.push(ch);
            while let Some(next) = chars.peek().copied() {
                if next.is_ascii_digit() {
                    digits.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            if digits.len() < 8 {
                for _ in digits.len()..8 {
                    fields.sort_key.push('0');
                }
            }
            fields.sort_key.push_str(&digits);
            word_start = false;
            continue;
        }
        if let Some(pinyin) = ch.to_pinyin() {
            let plain = pinyin.plain().to_ascii_lowercase();
            fields.sort_key.push_str(&plain);
            fields.pinyin_full.push_str(&plain);
            let initial = pinyin.first_letter().to_ascii_lowercase();
            fields.pinyin_initials.push_str(&initial);
            word_start = false;
            continue;
        }
        if ch.is_alphanumeric() {
            let lower = ch.to_ascii_lowercase();
            fields.sort_key.push(lower);
            fields.pinyin_full.push(lower);
            if word_start {
                fields.pinyin_initials.push(lower);
            }
            word_start = false;
            continue;
        }
        if ch.is_whitespace() || ch.is_ascii_punctuation() {
            if !fields.sort_key.ends_with(' ') && !fields.sort_key.is_empty() {
                fields.sort_key.push(' ');
            }
            word_start = true;
        } else {
            // Keep emoji and non-Latin symbols in the key so symbol-only
            // titles still have a deterministic order under '#'.
            fields.sort_key.push(ch);
            word_start = true;
        }
    }
    fields.sort_key = fields
        .sort_key
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    fields
}

/// Uppercase A-Z jump index for a sort key, or `#` for anything else.
pub(crate) fn index_letter(sort_key: &str) -> String {
    match sort_key.chars().next() {
        Some(ch) if ch.is_ascii_alphabetic() => ch.to_ascii_uppercase().to_string(),
        _ => "#".to_string(),
    }
}

/// Natural sort key shared by folder browsing: case-insensitive, numeric runs
/// compare by value, and Chinese characters sort by pinyin.
pub fn natural_sort_key(input: &str) -> String {
    sort_fields(input).sort_key
}
