use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use super::helpers::{file_stem, title_fold_key, trim_trailing_noise_for_extra};
use crate::naming::tokens::{normalize_fullwidth, re_cell, strip_emoji};

pub(super) fn clean_paren_candidate(input: &str) -> String {
    static RE_TRAIL: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_TRAIL, r"^(.*?)\s*[\(（]\s*(\d{1,4})\s*[\)）]\s*$");
    let mut current = input.trim().to_owned();
    loop {
        let noise_trimmed = trim_trailing_noise_for_extra(&current).trim_end();
        if noise_trimmed.len() != current.len() {
            current = noise_trimmed.to_owned();
            continue;
        }
        let Some(cap) = re.captures(&current) else {
            break;
        };
        let before = cap.get(1).unwrap().as_str().trim_end();
        if re.is_match(before) {
            current = before.to_owned();
            continue;
        }
        break;
    }
    current
}

pub(super) fn strip_paren_episode_base(input: &str, forced: u32) -> Option<String> {
    static RE_TRAIL: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_TRAIL, r"^(.*?)\s*[\(（]\s*(\d{1,4})\s*[\)）]\s*$");
    let cleaned = clean_paren_candidate(input);
    let cap = re.captures(&cleaned)?;
    let value = cap.get(2)?.as_str().parse::<u32>().ok()?;
    if value != forced {
        return None;
    }
    let base = cap.get(1)?.as_str().trim_end();
    if base.is_empty() {
        return None;
    }
    Some(base.to_owned())
}

/// Parenthesized episode numbers that form a real consecutive sequence for one
/// base name. Non-padded sequences need at least three entries starting at 1;
/// padded sequences need at least two consecutive entries.
pub(super) fn paren_episode_groups(file_names: &[&str]) -> Vec<Option<u32>> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"^(.*?)\s*[\(（]\s*(\d{1,4})\s*[\)）]\s*$");
    let mut parsed: Vec<Option<(String, u32, bool)>> = Vec::with_capacity(file_names.len());
    for file in file_names {
        let raw = file_stem(file);
        if !raw.contains('(') && !raw.contains('（') {
            parsed.push(None);
            continue;
        }
        let no_emoji = strip_emoji(raw);
        let fw = normalize_fullwidth(&no_emoji).into_owned();
        let cleaned = clean_paren_candidate(&fw);
        let trimmed = cleaned.trim();
        let Some(cap) = re.captures(trimmed) else {
            parsed.push(None);
            continue;
        };
        let base = cap.get(1).map(|m| m.as_str().trim()).unwrap_or("");
        let num_str = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        if base.is_empty()
            || !base
                .chars()
                .any(|c| c.is_alphanumeric() || crate::naming::tokens::is_cjk_ideograph(c))
        {
            parsed.push(None);
            continue;
        }
        let Ok(value) = num_str.parse::<u32>() else {
            parsed.push(None);
            continue;
        };
        if value == 0 || value > 9999 {
            parsed.push(None);
            continue;
        }
        let padded = num_str.len() >= 2 && num_str.starts_with('0');
        parsed.push(Some((title_fold_key(base), value, padded)));
    }
    let mut unparenthesized_keys: HashSet<String> = HashSet::new();
    for (idx, item) in parsed.iter().enumerate() {
        if item.is_some() {
            continue;
        }
        let raw = file_stem(file_names[idx]);
        let no_emoji = strip_emoji(raw);
        let fw = normalize_fullwidth(&no_emoji);
        let cleaned = clean_paren_candidate(&fw);
        unparenthesized_keys.insert(title_fold_key(cleaned.trim()));
    }
    let mut result = vec![None; file_names.len()];
    let mut groups: HashMap<String, Vec<(usize, u32, bool)>> = HashMap::new();
    for (idx, item) in parsed.iter().enumerate() {
        let Some((key, value, padded)) = item else {
            continue;
        };
        groups
            .entry(key.clone())
            .or_default()
            .push((idx, *value, *padded));
    }
    for (key, mut entries) in groups {
        // An unparenthesized file with the same base means the parenthesized
        // names are duplicate-download variants, not episodes.
        if unparenthesized_keys.contains(&key) {
            continue;
        }
        entries.sort_by_key(|(_, value, _)| *value);
        let unique_values: Vec<u32> = {
            let mut vals: Vec<u32> = entries.iter().map(|(_, value, _)| *value).collect();
            vals.dedup();
            vals
        };
        if unique_values.len() != entries.len() {
            continue;
        }
        let consecutive = unique_values.windows(2).all(|w| w[1] == w[0] + 1);
        if !consecutive {
            continue;
        }
        let all_padded = entries.iter().all(|(_, _, padded)| *padded);
        let valid = if all_padded {
            entries.len() >= 2
        } else {
            entries.len() >= 3
                && unique_values.first().copied() == Some(1)
                && unique_values.last().copied() == Some(entries.len() as u32)
        };
        if !valid {
            continue;
        }
        for (idx, value, _) in entries {
            result[idx] = Some(value);
        }
    }
    result
}
