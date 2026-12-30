use std::sync::OnceLock;

use regex::Regex;

use super::roman_seasons::leading_roman_token;
use super::titles::{
    detect_edition, extract_year, is_tag_only_text, split_title_candidates, ExtractedTitles,
};
use super::tokens::{is_cjk_ideograph, is_hangul, is_kana, is_year_number, lowercase_key, re_cell};

fn is_volume_tag(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)^(?:vol|volume|part|pt|disc|disk|cd|ep|episode|season|series)\.?\s*\d{0,3}$",
    );
    re.is_match(text.trim())
}

fn trailing_title_phrase_base(title: &str) -> Option<String> {
    let trimmed = title.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() < 5 {
        return None;
    }
    let split = trimmed.len() - 4;
    if !trimmed.is_char_boundary(split) {
        return None;
    }
    let year = trimmed[split..].parse::<u16>().ok()?;
    if !is_year_number(year as u32) || !trimmed[split..].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let before = &trimmed[..split];
    if !before.ends_with(' ') && !before.ends_with('.') && !before.ends_with('_') {
        return None;
    }
    let before = before.trim_end_matches([' ', '.', '_', '-']);
    let lower = before.to_lowercase();
    let dangling = [" of", " in", " the", " to", " from", " at", " on"]
        .iter()
        .any(|w| lower.ends_with(w))
        || before.ends_with('的')
        || before.ends_with('之');
    dangling.then(|| before.to_owned())
}

pub(crate) fn extract_protected_titles(
    title_region: &str,
    pend: usize,
    folder_match: Option<&str>,
    folder_year: Option<u16>,
) -> ExtractedTitles {
    let prefix_end = pend.min(title_region.len());
    if let Some(ft) = folder_match {
        let suffix_region = &title_region[prefix_end..];
        if suffix_region.trim().is_empty() && !ft.chars().any(|c| c.is_ascii_digit()) {
            return ExtractedTitles {
                titles: vec![ft.to_owned()],
                year: None,
                edition: detect_edition(title_region),
            };
        }
    }
    let mut prefix_titles = if let Some(ft) = folder_match {
        let mut out = vec![ft.to_owned()];
        if ft.chars().any(|c| c.is_ascii_digit()) {
            let ye = extract_year(ft);
            if ye.year.is_some() {
                let stripped = split_title_candidates(&ye.remaining);
                for t in stripped {
                    if out.iter().all(|x| lowercase_key(x) != lowercase_key(&t)) {
                        out.push(t);
                    }
                }
            } else if let Some(stripped) = trailing_title_phrase_base(ft) {
                out.push(stripped);
            }
        }
        out
    } else {
        split_title_candidates(title_region[..prefix_end].trim())
    };
    let suffix_region = &title_region[prefix_end..];
    let (year, suffix_titles_raw) = if suffix_region.trim().is_empty() {
        (None, Vec::new())
    } else {
        let probe = format!("x{suffix_region}");
        let ye = extract_year(&probe);
        let remaining = ye
            .remaining
            .strip_prefix('x')
            .unwrap_or(&ye.remaining)
            .to_owned();
        let keep_year_as_title = matches!((folder_year, ye.year), (Some(fy), Some(y)) if fy != y);
        if keep_year_as_title {
            (None, split_title_candidates(suffix_region))
        } else {
            let titles = if remaining.trim().is_empty() {
                Vec::new()
            } else {
                split_title_candidates(&remaining)
            };
            (ye.year, titles)
        }
    };
    let suffix_titles: Vec<String> = suffix_titles_raw
        .into_iter()
        .filter(|t| !is_tag_only_text(t) && !is_volume_tag(t))
        .collect();
    if !suffix_titles.is_empty() {
        let prefix_text = prefix_titles.first().cloned().unwrap_or_default();
        let first = suffix_titles[0].clone();
        let sep_absent = suffix_region.chars().next().is_some_and(|c| {
            !c.is_whitespace() && !matches!(c, '.' | '_' | '-' | '·' | '/' | '／')
        });
        let first_trimmed = first.trim();
        let first_short_latin = leading_roman_token(first_trimmed).is_some()
            || (first_trimmed.len() == 1 && first_trimmed.chars().all(|c| c.is_ascii_alphabetic()));
        let first_digit = first
            .trim()
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit());
        let movie_marker = first.contains("剧场版")
            || matches!(
                first_trimmed,
                "电影版" | "纪录片" | "新版" | "重制版" | "老版"
            );
        let has_cjk = |s: &str| {
            s.chars()
                .any(|c| is_cjk_ideograph(c) || is_kana(c) || is_hangul(c))
        };
        let prefix_cjk = has_cjk(&prefix_text);
        let first_cjk = has_cjk(&first);
        let lead_chars: String = suffix_region
            .chars()
            .take_while(|c| !c.is_alphanumeric() && !is_cjk_ideograph(*c))
            .collect();
        let dot_dash_lead =
            lead_chars.contains('-') && (lead_chars.contains('.') || lead_chars.contains('_'));
        let combine = sep_absent
            || first_short_latin
            || first_digit
            || movie_marker
            || dot_dash_lead
            || (!prefix_cjk && !first_cjk)
            || (!prefix_cjk && first_cjk);
        if combine && !prefix_text.is_empty() {
            let lead = &lead_chars;
            let sep = if sep_absent {
                ""
            } else if lead.contains('-') || lead.contains('–') || lead.contains('—') {
                " - "
            } else if suffix_region
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '.' | '_' | '·' | '/' | '／'))
            {
                " "
            } else {
                ""
            };
            let combined = format!("{prefix_text}{sep}{first}");
            let mut new_titles = vec![combined];
            for t in prefix_titles.into_iter().skip(1) {
                new_titles.push(t);
            }
            for t in suffix_titles.into_iter().skip(1) {
                new_titles.push(t);
            }
            prefix_titles = new_titles;
        } else {
            for t in suffix_titles {
                if !t.is_empty() {
                    prefix_titles.push(t);
                }
            }
        }
    }
    let edition = detect_edition(suffix_region).or_else(|| detect_edition(title_region));
    ExtractedTitles {
        titles: prefix_titles,
        year,
        edition,
    }
}
