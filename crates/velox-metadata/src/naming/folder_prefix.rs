use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use super::tokens::{normalize_fullwidth, re_cell, strip_copy_markers, strip_emoji};
use super::ParsedTitle;

pub(crate) fn fold_key(s: &str) -> String {
    let normalized = normalize_fullwidth(s);
    let mut out = String::with_capacity(normalized.len());
    for c in normalized.chars() {
        if c.is_whitespace() || matches!(c, '.' | '_' | '-' | '．' | '－' | '　') {
            continue;
        }
        for lc in c.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn is_ignored_fold_char(c: char) -> bool {
    c.is_whitespace() || matches!(c, '.' | '_' | '-' | '．' | '－' | '　')
}

/// Whether `end` falls inside a run of digits, such as the middle of a year.
fn splits_digits(work: &str, end: usize) -> bool {
    work[..end].ends_with(|c: char| c.is_ascii_digit())
        && work[end..].starts_with(|c: char| c.is_ascii_digit())
}

fn boundary_ok(next: Option<char>, last: Option<char>) -> bool {
    let Some(c) = next else { return true };
    if c.is_ascii_digit() {
        return true;
    }
    if !c.is_alphanumeric() {
        return true;
    }
    if c == '第' {
        return true;
    }
    if c.is_ascii_alphabetic() {
        return last.is_some_and(|l| !l.is_ascii());
    }
    false
}

fn match_key_prefix(work: &str, target: &str) -> Option<usize> {
    if target.is_empty() {
        return None;
    }
    let mut target_chars = target.chars().peekable();
    for (idx, ch) in work.char_indices() {
        if is_ignored_fold_char(ch) {
            continue;
        }
        for lc in ch.to_lowercase() {
            if target_chars.next() != Some(lc) {
                return None;
            }
        }
        if target_chars.peek().is_none() {
            let end = idx + ch.len_utf8();
            let next = work[end..].chars().next();
            let last_visible = work[..end]
                .chars()
                .rev()
                .find(|c| !is_ignored_fold_char(*c));
            if boundary_ok(next, last_visible) && !splits_digits(work, end) {
                return Some(end);
            }
            return None;
        }
    }
    None
}

pub(crate) fn title_needs_protection(title: &str) -> bool {
    title.chars().any(|c| {
        c.is_ascii_digit() || ('０'..='９').contains(&c) || matches!(c, '季' | '第' | '期')
    }) || super::tokens::contains_ascii_ci(title, "season")
        || super::tokens::contains_ascii_ci(title, "series")
}

pub(crate) fn folder_prefix_index(titles: &[ParsedTitle]) -> Vec<(String, String)> {
    titles
        .iter()
        .filter_map(|title| {
            let key = fold_key(&title.text);
            (!key.is_empty()).then(|| (key, title.text.clone()))
        })
        .collect()
}

pub(crate) fn match_folder_prefix(
    work: &str,
    index: &[(String, String)],
) -> Option<(usize, String)> {
    let mut best: Option<(usize, String)> = None;
    for (key, text) in index {
        if let Some(end) = match_key_prefix(work, key) {
            if best.as_ref().is_none_or(|(b, _)| end > *b) {
                best = Some((end, text.clone()));
            }
        }
    }
    best
}

pub(crate) fn simple_stem(file: &str) -> &str {
    match file.rfind('.') {
        Some(0) => "",
        Some(pos) if pos > 0 => &file[..pos],
        _ => file,
    }
}

pub(crate) fn clean_probe_stem(file: &str) -> String {
    let raw = simple_stem(file);
    let no_emoji = strip_emoji(raw);
    let fw = normalize_fullwidth(&no_emoji).into_owned();
    let no_copy = strip_copy_markers(&fw);
    let (stripped, _) = super::titles::strip_leading_groups(no_copy.as_ref());
    stripped
}

#[derive(Default)]
struct PrefixTrieNode {
    children: HashMap<char, PrefixTrieNode>,
    terminal: bool,
}

#[derive(Default)]
pub(crate) struct FallbackPrefixIndex {
    root: PrefixTrieNode,
}

impl FallbackPrefixIndex {
    fn insert(&mut self, key: &str) {
        let mut node = &mut self.root;
        for ch in key.chars() {
            node = node.children.entry(ch).or_default();
        }
        node.terminal = true;
    }
}

/// A year right before the episode marker dates the release. Keeping it in
/// the shared prefix would make it part of the title.
fn without_release_year(prefix: &str) -> &str {
    let Some(start) = prefix.len().checked_sub(4) else {
        return prefix;
    };
    let is_year = prefix
        .get(start..)
        .filter(|tail| tail.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|tail| tail.parse::<u32>().ok())
        .is_some_and(super::tokens::is_year_number);
    if !is_year {
        return prefix;
    }
    let head = &prefix[..start];
    let name = head.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, '.' | '_' | '-' | '．' | '－')
    });
    if name.is_empty() || name.len() == head.len() {
        prefix
    } else {
        name
    }
}

pub(crate) fn fallback_prefix_keys(file_names: &[&str]) -> FallbackPrefixIndex {
    if file_names.len() < 3 {
        return FallbackPrefixIndex::default();
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for file in file_names {
        let work = clean_probe_stem(file);
        let hit_start = super::numbering::detect_numbering(&work)
            .map(|h| h.start)
            .or_else(|| {
                static RE_TRAIL: OnceLock<Regex> = OnceLock::new();
                let re = re_cell(&RE_TRAIL, r"(?:^|[^\p{Han}A-Za-z0-9])(\d{1,4})(?:v\d+)?$");
                // The match may start at a separator; find the digit run by hand.
                let trimmed_end = work.trim_end();
                re.captures(trimmed_end).and_then(|cap| {
                    cap.get(1).map(|m| {
                        let mut s = m.start();
                        while s > 0 && trimmed_end.as_bytes()[s - 1].is_ascii_digit() {
                            s -= 1;
                        }
                        s
                    })
                })
            });
        let Some(start) = hit_start else { continue };
        let prefix = work[..start].trim_end_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | '．' | '－')
        });
        let key = fold_key(without_release_year(prefix));
        if key.is_empty() {
            continue;
        }
        *counts.entry(key).or_insert(0) += 1;
    }
    let mut index = FallbackPrefixIndex::default();
    for (key, count) in counts {
        if count >= 3 {
            index.insert(&key);
        }
    }
    index
}

pub(crate) fn match_fallback_prefix(work: &str, index: &FallbackPrefixIndex) -> Option<usize> {
    let mut node = &index.root;
    let mut best: Option<usize> = None;
    for (idx, ch) in work.char_indices() {
        if is_ignored_fold_char(ch) {
            continue;
        }
        for lc in ch.to_lowercase() {
            let Some(next) = node.children.get(&lc) else {
                return best;
            };
            node = next;
            if node.terminal {
                let end = idx + ch.len_utf8();
                let next_char = work[end..].chars().next();
                let last_visible = work[..end]
                    .chars()
                    .rev()
                    .find(|c| !is_ignored_fold_char(*c));
                if boundary_ok(next_char, last_visible)
                    && !splits_digits(work, end)
                    && best.is_none_or(|b| end > b)
                {
                    best = Some(end);
                }
            }
        }
    }
    best
}

pub(crate) fn mask_prefix(text: &str, end: usize) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, ch) in text.char_indices() {
        if idx < end {
            for _ in 0..ch.len_utf8() {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out
}
