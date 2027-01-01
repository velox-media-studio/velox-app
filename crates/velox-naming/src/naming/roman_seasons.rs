use super::numbering::NumberingHit;
use super::Numbering;

pub(crate) fn split_trailing_roman(title: &str) -> Option<(String, u32)> {
    let trimmed = title.trim();
    let last = trimmed.chars().next_back()?;
    if !matches!(last.to_ascii_lowercase(), 'i' | 'v' | 'x') {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    const TOKENS: [(&str, u32); 7] = [
        ("viii", 8),
        ("vii", 7),
        ("iii", 3),
        ("ix", 9),
        ("vi", 6),
        ("iv", 4),
        ("ii", 2),
    ];
    for (tok, value) in TOKENS {
        if !lower.ends_with(tok) {
            continue;
        }
        if trimmed.len() <= tok.len() || !trimmed.is_char_boundary(trimmed.len() - tok.len()) {
            continue;
        }
        let token_start = trimmed.len() - tok.len();
        let before = &trimmed[..token_start];
        let Some(prev) = before.chars().next_back() else {
            continue;
        };
        if prev.is_ascii_alphanumeric() {
            continue;
        }
        let base = before.trim_end_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | '·' | '．' | '－')
        });
        if base.is_empty() || !base.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        return Some((base.to_owned(), value));
    }
    None
}

pub(crate) fn leading_roman_token(text: &str) -> Option<(String, u32)> {
    let trimmed = text.trim_start();
    let first = trimmed.chars().next()?;
    if !first.is_ascii_alphabetic() || !matches!(first.to_ascii_uppercase(), 'I' | 'V' | 'X') {
        return None;
    }
    let upper: String = trimmed
        .chars()
        .take(5)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    const TOKENS: [(&str, u32); 7] = [
        ("VIII", 8),
        ("VII", 7),
        ("III", 3),
        ("IX", 9),
        ("VI", 6),
        ("IV", 4),
        ("II", 2),
    ];
    for (tok, value) in TOKENS {
        if upper.starts_with(tok) && trimmed.len() >= tok.len() {
            let after = trimmed.get(tok.len()..).and_then(|s| s.chars().next());
            if after.is_none_or(|c| !c.is_ascii_alphanumeric()) {
                let raw = trimmed[..tok.len()].to_owned();
                return Some((raw, value));
            }
        }
    }
    None
}

pub(crate) fn apply_roman_season(
    own_titles: &mut [String],
    hit: Option<&NumberingHit>,
    work_num: &str,
    path_is_movie: bool,
) -> (Option<String>, Option<u32>) {
    if path_is_movie || own_titles.is_empty() {
        return (None, None);
    }
    let Some(hit) = hit else { return (None, None) };
    if !matches!(
        hit.numbering,
        Numbering::Running { .. } | Numbering::Season { .. }
    ) {
        return (None, None);
    }
    if let Some((base, season)) = split_trailing_roman(&own_titles[0]) {
        let original = own_titles[0].clone();
        own_titles[0] = base;
        return (Some(original), Some(season));
    }
    if let Some((token, season)) = leading_roman_token(&work_num[hit.start..]) {
        let original = format!("{} {}", own_titles[0].trim(), token);
        return (Some(original), Some(season));
    }
    (None, None)
}
