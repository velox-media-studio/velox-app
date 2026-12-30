use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use super::numbering::{
    apply_folder_season, detect_short_date, DateHit, FolderSeason, HitStrength, NumberingHit,
};
use super::titles::{
    detect_edition, extract_year, is_tag_only_text, split_title_candidates, ExtractedTitles,
};
use super::tokens::{
    is_cjk_ideograph, is_hangul, is_kana, is_year_number, lowercase_key, normalize_fullwidth,
    normalize_spaces, re_cell, strip_copy_markers, strip_emoji,
};
use super::{Numbering, ParsedTitle};

fn fold_key(s: &str) -> String {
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
            if boundary_ok(next, last_visible) {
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

fn simple_stem(file: &str) -> &str {
    match file.rfind('.') {
        Some(0) => "",
        Some(pos) if pos > 0 => &file[..pos],
        _ => file,
    }
}

fn clean_probe_stem(file: &str) -> String {
    let raw = simple_stem(file);
    let no_emoji = strip_emoji(raw);
    let fw = normalize_fullwidth(&no_emoji).into_owned();
    let no_copy = strip_copy_markers(&fw);
    let (stripped, _) = super::titles::strip_leading_groups(no_copy.as_ref());
    stripped
}

pub(crate) fn fallback_prefix_keys(file_names: &[&str]) -> Vec<String> {
    if file_names.len() < 3 {
        return Vec::new();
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
        let key = fold_key(prefix);
        if key.is_empty() {
            continue;
        }
        *counts.entry(key).or_insert(0) += 1;
    }
    let mut keys: Vec<String> = counts
        .into_iter()
        .filter_map(|(k, n)| (n >= 3).then_some(k))
        .collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
    keys
}

pub(crate) fn match_fallback_prefix(work: &str, keys: &[String]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for key in keys {
        if let Some(end) = match_key_prefix(work, key) {
            if best.is_none_or(|b| end > b) {
                best = Some(end);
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

pub(crate) fn is_disc_part_folder(seg: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)^(?:disc|disk|cd)[ ._-]*\d{1,3}$|^碟[ ._-]*\d{1,3}$|^第[ ._-]*\d{1,3}碟$",
    );
    re.is_match(seg.trim())
}

pub(crate) fn special_subfolder_label(seg: &str) -> Option<String> {
    let lower = seg.trim().to_ascii_lowercase();
    match lower.as_str() {
        "ova" => Some("OVA".to_owned()),
        "oad" => Some("OAD".to_owned()),
        "sp" => Some("SP".to_owned()),
        "番外" | "番外篇" => Some("番外".to_owned()),
        _ => None,
    }
}

fn valid_calendar_date(year: u32, month: u32, day: u32) -> bool {
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= max_day
}

pub(crate) fn detect_leading_date(work: &str) -> Option<DateHit> {
    if !work.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
        return None;
    }
    static RE_8: OnceLock<Regex> = OnceLock::new();
    static RE_6: OnceLock<Regex> = OnceLock::new();
    let re8 = re_cell(&RE_8, r"^((?:19|20)\d{2})(\d{2})(\d{2})(?:$|[ ._-])");
    if let Some(cap) = re8.captures(work) {
        let y = cap.get(1)?.as_str().parse::<u32>().ok()?;
        let m = cap.get(2)?.as_str().parse::<u32>().ok()?;
        let d = cap.get(3)?.as_str().parse::<u32>().ok()?;
        if is_year_number(y) && valid_calendar_date(y, m, d) {
            return Some(DateHit {
                year: y as u16,
                month: m as u8,
                day: d as u8,
                start: 0,
                end: cap.get(3)?.end(),
            });
        }
    }
    let re6 = re_cell(&RE_6, r"^(\d{2})(\d{2})(\d{2})(?:$|[ ._-])");
    if let Some(cap) = re6.captures(work) {
        let yy = cap.get(1)?.as_str().parse::<u32>().ok()?;
        let m = cap.get(2)?.as_str().parse::<u32>().ok()?;
        let d = cap.get(3)?.as_str().parse::<u32>().ok()?;
        let y = 2000 + yy;
        if is_year_number(y) && valid_calendar_date(y, m, d) {
            return Some(DateHit {
                year: y as u16,
                month: m as u8,
                day: d as u8,
                start: 0,
                end: cap.get(3)?.end(),
            });
        }
    }
    None
}

fn season_episode_captures(work: &str) -> Option<(u32, u32, usize, usize)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?:^|[^0-9A-Za-z])(\d{1,2})-(\d{2})(?:$|[^0-9A-Za-z])",
    );
    for cap in re.captures_iter(work) {
        let s_str = cap.get(1)?.as_str();
        if s_str.starts_with('0') {
            continue;
        }
        let Ok(season) = s_str.parse::<u32>() else {
            continue;
        };
        let Ok(episode) = cap.get(2)?.as_str().parse::<u32>() else {
            continue;
        };
        if !(1..=30).contains(&season) || episode == 0 {
            continue;
        }
        return Some((season, episode, cap.get(1)?.start(), cap.get(2)?.end()));
    }
    None
}

fn raw_has_digit_hyphen_digit(file: &str) -> bool {
    fn is_digit(ch: char) -> bool {
        ch.is_ascii_digit() || ('０'..='９').contains(&ch)
    }
    let stem = simple_stem(file);
    let mut prev_digit = false;
    let mut pending_hyphen = false;
    for ch in stem.chars() {
        if is_digit(ch) {
            if pending_hyphen {
                return true;
            }
            prev_digit = true;
            pending_hyphen = false;
        } else if (ch == '-' || ch == '－') && prev_digit {
            prev_digit = false;
            pending_hyphen = true;
        } else {
            prev_digit = false;
            pending_hyphen = false;
        }
    }
    false
}

pub(crate) fn have_season_episode_shape(file_names: &[&str]) -> bool {
    let mut count = 0usize;
    for file in file_names {
        if !raw_has_digit_hyphen_digit(file) {
            continue;
        }
        let clean = clean_probe_stem(file);
        if season_episode_captures(&clean).is_some() {
            count += 1;
            if count >= 2 {
                return true;
            }
        }
    }
    false
}

pub(crate) fn detect_season_episode_hit(work: &str) -> Option<NumberingHit> {
    let (season, episode, start, end) = season_episode_captures(work)?;
    Some(NumberingHit {
        numbering: Numbering::Season {
            season,
            episodes: vec![episode],
            explicit_season: true,
        },
        start,
        end,
        strength: HitStrength::Strong,
        extra_part: None,
    })
}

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

pub(crate) fn apply_ep_prefix_short_date(
    hit: Option<NumberingHit>,
    work_num: &str,
    part: Option<u32>,
    folder_season: Option<FolderSeason>,
) -> Option<NumberingHit> {
    let mut hit = hit?;
    if let Numbering::Running { episodes } = &hit.numbering {
        if episodes.len() == 1
            && work_num
                .get(hit.start..)
                .is_some_and(|rest| rest.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("EP")))
        {
            if let Some(short) = detect_short_date(work_num) {
                if short.start >= hit.end {
                    let issue = episodes[0];
                    let mut numbering = Numbering::Date {
                        season: None,
                        year: short.year,
                        month: short.month,
                        day: short.day,
                        part,
                        issue: Some(issue),
                    };
                    numbering = apply_folder_season(numbering, folder_season);
                    hit = NumberingHit {
                        numbering,
                        start: hit.start,
                        end: short.end.min(work_num.len()),
                        strength: HitStrength::Strong,
                        extra_part: part,
                    };
                }
            }
        }
    }
    Some(hit)
}

pub(crate) fn split_leading_date(work: &str) -> (Option<DateHit>, Option<String>) {
    let Some(date) = detect_leading_date(work) else {
        return (None, None);
    };
    let rest = work[date.end..]
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | '．' | '－')
        })
        .to_owned();
    (Some(date), Some(rest))
}

pub(crate) fn apply_season_episode_override(
    hit: Option<NumberingHit>,
    work_num: &str,
    group: bool,
) -> Option<NumberingHit> {
    if !group {
        return hit;
    }
    let replace = matches!(
        hit.as_ref().map(|h| &h.numbering),
        None | Some(Numbering::Running { .. })
    );
    if replace {
        if let Some(se_hit) = detect_season_episode_hit(work_num) {
            return Some(se_hit);
        }
    }
    hit
}

pub(crate) fn apply_leading_date(
    hit: Option<NumberingHit>,
    ld: DateHit,
    work_num: &str,
    part: Option<u32>,
    folder_season: Option<FolderSeason>,
) -> NumberingHit {
    let date_numbering = |issue: Option<u32>| {
        let mut n = Numbering::Date {
            season: None,
            year: ld.year,
            month: ld.month,
            day: ld.day,
            part,
            issue,
        };
        n = apply_folder_season(n, folder_season);
        n
    };
    match hit {
        Some(mut h) => match &h.numbering {
            Numbering::Running { episodes } => {
                let issue = episodes.first().copied();
                let start = h.start;
                let end = h.end;
                NumberingHit {
                    numbering: date_numbering(issue),
                    start,
                    end,
                    strength: HitStrength::Strong,
                    extra_part: part,
                }
            }
            Numbering::None => {
                let start = h.start;
                let end = h.end;
                h.numbering = date_numbering(detect_issue_pos(work_num));
                NumberingHit {
                    numbering: h.numbering,
                    start,
                    end,
                    strength: HitStrength::Strong,
                    extra_part: part,
                }
            }
            _ => h,
        },
        None => NumberingHit {
            numbering: date_numbering(detect_issue_pos(work_num)),
            start: work_num.len(),
            end: work_num.len(),
            strength: HitStrength::Strong,
            extra_part: part,
        },
    }
}

fn detect_issue_pos(work: &str) -> Option<u32> {
    super::numbering::detect_issue(work)
}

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
        let movie_marker = first.contains("剧场版") || first.contains("电影版");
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

pub(crate) fn convert_bare_special_folder(
    numbering: &mut Numbering,
    label: Option<&str>,
    bare_number: bool,
) -> bool {
    if !bare_number {
        return false;
    }
    let Some(label) = label else { return false };
    if label == "SP" {
        return false;
    }
    if let Numbering::Running { episodes } = numbering {
        if let Some(n) = episodes.first().copied() {
            *numbering = Numbering::Special {
                number: Some(n),
                label: label.to_owned(),
            };
            return true;
        }
    }
    false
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

pub(crate) fn is_pure_numeric_title(title: &str) -> bool {
    let t = title.trim();
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
}

pub(crate) fn is_suspicious_title(title: &str) -> bool {
    let t = normalize_spaces(title.trim());
    if t.is_empty() {
        return true;
    }
    if t.chars().any(|c| c.is_ascii_digit()) {
        if is_pure_numeric_title(&t) {
            return true;
        }
        static RE_DATE: OnceLock<Regex> = OnceLock::new();
        let date_re = re_cell(
            &RE_DATE,
            r"^(?:(?:19|20)\d{2}[-./年]\d{1,2}(?:[-./月]\d{1,2})?日?|\d{1,2}[-./月]\d{1,2}日?)$",
        );
        if date_re.is_match(&t) {
            return true;
        }
        static RE_SE: OnceLock<Regex> = OnceLock::new();
        let se_re = re_cell(
            &RE_SE,
            r"(?i)^[\[\(]?S\d{1,2}[ ._-]?E\d{1,4}(?:[ ._-]?E?\d{1,4})*(?:[ ._-]?(?:END|FIN|COMPLETE|完|全集))?[\]\)]?$",
        );
        if se_re.is_match(&t) {
            return true;
        }
        static RE_EP: OnceLock<Regex> = OnceLock::new();
        let ep_re = re_cell(&RE_EP, r"(?i)^(?:EP?|S)\s*[ ._-]?\d{1,4}$");
        if ep_re.is_match(&t) {
            return true;
        }
        static RE_STRUCT: OnceLock<Regex> = OnceLock::new();
        let struct_re = re_cell(
            &RE_STRUCT,
            r"(?i)^(?:disc|disk|cd|dvd|bd|part|pt|ep|episode|season|series|vol|volume|s)\s*\d{1,3}$",
        );
        if struct_re.is_match(&t) {
            return true;
        }
        static RE_CN_NUM: OnceLock<Regex> = OnceLock::new();
        let cn_num_re = re_cell(
            &RE_CN_NUM,
            r"^(?:第\s*)?\d{1,3}\s*(?:碟|集|话|話|期|季|部|卷|章|回)$",
        );
        if cn_num_re.is_match(&t) {
            return true;
        }
        static RE_TECH: OnceLock<Regex> = OnceLock::new();
        let tech_re = re_cell(
            &RE_TECH,
            r"(?i)^(?:\d{3,4}[pi]|4k|uhd|hdr10\+?|hdr|dv|dovi|hlg|x264|x265|h\.?264|h\.?265|hevc|avc|av1|aac|flac|ac3|eac3|ddp|dts|atmos|truehd|opus|mp3|10bit|ma10p|hi10p|60fps|web-?dl|webrip|bdrip|brrip|blu-?ray|remux|hdtv|hdtvrip|dvdrip)$",
        );
        if tech_re.is_match(&t) {
            return true;
        }
    }
    if t.bytes().any(|b| b.is_ascii_alphabetic()) {
        static RE_ROLE: OnceLock<Regex> = OnceLock::new();
        let role_re = re_cell(
            &RE_ROLE,
            r"(?i)^(?:ova|oad|sp|sps|special|specials|extra|extras|bonus|featurettes?|trailers?|samples?|making[ ._-]?of|behind[ ._-]?the[ ._-]?scenes|deleted[ ._-]?scenes)\s*\d{0,3}$",
        );
        if role_re.is_match(&t) {
            return true;
        }
    }
    static RE_ROLE_CN: OnceLock<Regex> = OnceLock::new();
    let role_cn_re = re_cell(
        &RE_ROLE_CN,
        r"^(?:特典映像|映像特典|特典|特典影像|花絮|幕后|预告|预告片|特报|番外篇?|特别篇|特別篇|总集篇|先导片?|特辑|制作特辑|メイキング)\s*\d{0,3}$",
    );
    if role_cn_re.is_match(&t) {
        return true;
    }
    [
        "正片",
        "movie",
        "movies",
        "film",
        "video",
        "mv",
        "untitled",
        "未命名",
    ]
    .iter()
    .any(|w| t.eq_ignore_ascii_case(w))
}

pub(crate) fn title_keys_contain(a: &str, b: &str) -> bool {
    if a.trim() == b.trim() {
        return true;
    }
    let ka = fold_key(a);
    let kb = fold_key(b);
    if ka.is_empty() || kb.is_empty() {
        return false;
    }
    ka.contains(&kb) || kb.contains(&ka)
}

pub(crate) fn has_episode_number(numbering: &Numbering) -> bool {
    match numbering {
        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
            !episodes.is_empty()
        }
        Numbering::Date { issue, .. } => issue.is_some(),
        _ => false,
    }
}
