use std::sync::OnceLock;

use regex::Regex;

use super::tokens::{
    contains_ascii_ci, is_technical_number, is_year_number, parse_number_token, re_cell,
};
use super::Numbering;

mod episode;
mod special;

use episode::*;
use special::*;

const CN_NUM: &str = r"[0-9零〇一二两三四五六七八九十百]{1,6}";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HitStrength {
    /// An explicit episode/season marker written in the filename.
    Strong,
    /// A weak bracket or bare-number marker that is usually confirmed by
    /// sibling comparison.
    Weak,
}

#[derive(Debug, Clone)]
pub(crate) struct NumberingHit {
    pub numbering: Numbering,
    pub start: usize,
    pub end: usize,
    pub strength: HitStrength,
    pub extra_part: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderSeason {
    Regular(u32),
    Special,
}

fn prev_boundary_ok(s: &str, pos: usize) -> bool {
    match s[..pos].chars().next_back() {
        None => true,
        Some(c) => !c.is_ascii_alphanumeric(),
    }
}

fn expand_range(last: u32, target: u32, episodes: &mut Vec<u32>) {
    if target == last {
        return;
    }
    if target > last && target - last <= 500 {
        for n in (last + 1)..=target {
            episodes.push(n);
        }
    } else {
        episodes.push(target);
    }
}

fn contains_year_token(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start == 4 {
                if let Ok(v) = text[start..i].parse::<u32>() {
                    if is_year_number(v) {
                        return true;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    false
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DateHit {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub start: usize,
    pub end: usize,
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

pub(crate) fn detect_full_date(work: &str) -> Option<DateHit> {
    static RE_DATE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_DATE,
        r"(?:^|[^0-9])((?:19|20)\d{2})[年./_-]?(\d{1,2})[月./_-]?(\d{1,2})(?:日|号)?(?:$|[^0-9])",
    );
    for cap in re.captures_iter(work) {
        let ym = cap.get(1).unwrap();
        let mm = cap.get(2).unwrap();
        let dm = cap.get(3).unwrap();
        let year = ym.as_str().parse::<u32>().ok()?;
        let month = mm.as_str().parse::<u32>().ok()?;
        let day = dm.as_str().parse::<u32>().ok()?;
        if !is_year_number(year) || !valid_calendar_date(year, month, day) {
            continue;
        }
        let mut end = dm.end();
        let tail = &work[end..];
        if tail.starts_with('期') {
            end += '期'.len_utf8();
        }
        return Some(DateHit {
            year: year as u16,
            month: month as u8,
            day: day as u8,
            start: ym.start(),
            end,
        });
    }
    None
}

pub(crate) fn detect_short_date(work: &str) -> Option<DateHit> {
    static RE_SHORT: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_SHORT, r"(?:^|[^0-9])(\d{2})(\d{2})(\d{2})(?:$|[^0-9])");
    for cap in re.captures_iter(work) {
        let y = cap.get(1).unwrap();
        let m = cap.get(2).unwrap();
        let d = cap.get(3).unwrap();
        let yy = y.as_str().parse::<u32>().ok()?;
        let month = m.as_str().parse::<u32>().ok()?;
        let day = d.as_str().parse::<u32>().ok()?;
        let year = 2000 + yy;
        if !is_year_number(year) || !valid_calendar_date(year, month, day) {
            continue;
        }
        return Some(DateHit {
            year: year as u16,
            month: month as u8,
            day: day as u8,
            start: y.start(),
            end: d.end(),
        });
    }
    None
}

pub(crate) fn detect_issue_pos(work: &str) -> Option<(u32, usize, usize)> {
    static RE_ISSUE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_ISSUE, &format!(r"第\s*({CN_NUM})\s*期"));
    let cap = re.captures(work)?;
    let number = parse_number_token(cap.get(1)?.as_str())?;
    let full = cap.get(0)?;
    Some((number, full.start(), full.end()))
}

pub(crate) fn detect_issue(work: &str) -> Option<u32> {
    detect_issue_pos(work).map(|(n, _, _)| n)
}

fn match_date(work: &str) -> Option<NumberingHit> {
    let hit = detect_full_date(work)?;
    let season_only = detect_season_only(work);
    let mut start = hit.start;
    if let Some((_season, s_start, _)) = season_only {
        start = start.min(s_start);
    }
    let season = season_only.map(|(s, _, _)| s);
    let issue_pos = detect_issue_pos(work);
    if let Some((_, issue_start, _)) = issue_pos {
        start = start.min(issue_start);
    }
    let issue = issue_pos.map(|(n, _, _)| n);
    let mut part = None;
    let tail = &work[hit.end..];
    let trimmed = tail.trim_start();
    let ws = tail.len() - trimmed.len();
    if let Some(ch) = trimmed.chars().next() {
        if ch == '上' {
            part = Some(1);
        } else if ch == '中' || ch == '下' {
            part = Some(2);
        }
    }
    let mut end = hit.end;
    if ws > 0 && ws <= 2 && part.is_some() {
        end += ws;
    }
    if part.is_some() {
        // Include parentheses around the part marker when present.
        while end < work.len() {
            let ch = work[end..].chars().next().unwrap();
            if matches!(ch, '）' | ')' | '上' | '中' | '下') {
                end += ch.len_utf8();
            } else {
                break;
            }
        }
    }
    Some(NumberingHit {
        numbering: Numbering::Date {
            season,
            year: hit.year,
            month: hit.month,
            day: hit.day,
            part,
            issue,
        },
        start,
        end,
        strength: HitStrength::Strong,
        extra_part: part,
    })
}

pub(crate) fn detect_month_day(work: &str) -> Option<(u8, u8, usize, usize)> {
    if !work.contains('月') {
        return None;
    }
    static RE_MD: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_MD, r"(?:^|[^0-9])(\d{1,2})月(\d{1,2})[日号]");
    for cap in re.captures_iter(work) {
        let mm = cap.get(1).unwrap();
        let dd = cap.get(2).unwrap();
        let month = mm.as_str().parse::<u32>().ok()?;
        let day = dd.as_str().parse::<u32>().ok()?;
        if !valid_calendar_date(2024, month, day) {
            continue;
        }
        let full = cap.get(0).unwrap();
        return Some((month as u8, day as u8, mm.start(), full.end()));
    }
    None
}

pub(crate) fn detect_mmdd(text: &str, year: u16) -> Option<(u8, u8, usize, usize)> {
    let trimmed = text.trim();
    if trimmed.len() != 4 || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let month = trimmed[..2].parse::<u32>().ok()?;
    let day = trimmed[2..].parse::<u32>().ok()?;
    if !valid_calendar_date(year as u32, month, day) {
        return None;
    }
    let start = text.find(trimmed).unwrap_or(0);
    Some((month as u8, day as u8, start, start + 4))
}

/// Detect a season-only marker (`S02`, `Season 2`, or a Chinese numeral season) and
/// return `(season, start, end)`.
fn parse_english_season_word(word: &str) -> Option<u32> {
    let w = word.trim().to_ascii_lowercase();
    let w = w
        .strip_suffix("first")
        .map(|_| "one")
        .or_else(|| w.strip_suffix("second").map(|_| "two"))
        .or_else(|| w.strip_suffix("third").map(|_| "three"))
        .or_else(|| w.strip_suffix("fourth").map(|_| "four"))
        .or_else(|| w.strip_suffix("fifth").map(|_| "five"))
        .or_else(|| w.strip_suffix("sixth").map(|_| "six"))
        .or_else(|| w.strip_suffix("seventh").map(|_| "seven"))
        .or_else(|| w.strip_suffix("eighth").map(|_| "eight"))
        .or_else(|| w.strip_suffix("ninth").map(|_| "nine"))
        .or_else(|| w.strip_suffix("tenth").map(|_| "ten"))
        .or_else(|| w.strip_suffix("eleventh").map(|_| "eleven"))
        .or_else(|| w.strip_suffix("twelfth").map(|_| "twelve"))
        .or_else(|| w.strip_suffix("thirteenth").map(|_| "thirteen"))
        .or_else(|| w.strip_suffix("fourteenth").map(|_| "fourteen"))
        .or_else(|| w.strip_suffix("fifteenth").map(|_| "fifteen"))
        .or_else(|| w.strip_suffix("sixteenth").map(|_| "sixteen"))
        .or_else(|| w.strip_suffix("seventeenth").map(|_| "seventeen"))
        .or_else(|| w.strip_suffix("eighteenth").map(|_| "eighteen"))
        .or_else(|| w.strip_suffix("nineteenth").map(|_| "nineteen"))
        .or_else(|| w.strip_suffix("twentieth").map(|_| "twenty"))
        .unwrap_or(w.as_str());
    let n = match w {
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        "twenty" => 20,
        _ => word.parse::<u32>().ok()?,
    };
    if (1..=99).contains(&n) {
        Some(n)
    } else {
        None
    }
}

pub(crate) fn detect_season_only(work: &str) -> Option<(u32, usize, usize)> {
    static RE_S: OnceLock<Regex> = OnceLock::new();
    static RE_SEASON: OnceLock<Regex> = OnceLock::new();
    static RE_CN: OnceLock<Regex> = OnceLock::new();

    let re_s = re_cell(&RE_S, r"(?i)(?:^|[^A-Za-z0-9])S(\d{1,2})(?:$|[^A-Za-z0-9])");
    for cap in re_s.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        // Do not treat the S of S01E02 as a season-only hit.
        let after = &work[sm.end()..];
        if after.starts_with('E') || after.starts_with('e') {
            continue;
        }
        if after.starts_with('.') {
            // `S01.E02` is handled by the S/E matcher; reject if an E follows.
            let rest = after.trim_start_matches('.');
            if rest.starts_with('E') || rest.starts_with('e') {
                continue;
            }
        }
        let season = sm.as_str().parse::<u32>().ok().unwrap_or(0);
        let full = cap.get(0).unwrap();
        let start = sm.start() - 1; // literal 'S'
        let end = sm.end();
        let _ = full;
        return Some((season, start, end));
    }
    let re_season = re_cell(
        &RE_SEASON,
        r"(?i)(?:Season|Series|Book)[ ._-]*(one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|\d{1,2})(?:st|nd|rd|th)?",
    );
    if let Some(cap) = re_season.captures(work) {
        let sm = cap.get(1).unwrap();
        if let Some(season) = parse_english_season_word(sm.as_str()) {
            return Some((
                season,
                cap.get(0).unwrap().start(),
                cap.get(0).unwrap().end(),
            ));
        }
    }
    static RE_KO_SEASON: OnceLock<Regex> = OnceLock::new();
    let re_ko = re_cell(&RE_KO_SEASON, r"시즌\s*(\d{1,2})");
    if let Some(cap) = re_ko.captures(work) {
        let sm = cap.get(1).unwrap();
        if let Ok(season) = sm.as_str().parse::<u32>() {
            return Some((
                season,
                cap.get(0).unwrap().start(),
                cap.get(0).unwrap().end(),
            ));
        }
    }
    let re_cn = re_cell(&RE_CN, &format!(r"第?\s*({CN_NUM})\s*季"));
    for cap in re_cn.captures_iter(work) {
        let nm = cap.get(1).unwrap();
        let Some(season) = parse_number_token(nm.as_str()) else {
            continue;
        };
        let full = cap.get(0).unwrap();
        // Require the Chinese season marker or a boundary so a title ending in a season character is not eaten.
        let text = full.as_str();
        if !text.contains('第') && !nm.as_str().chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        return Some((season, full.start(), full.end()));
    }
    None
}

fn match_bare_season_period(work: &str) -> Option<NumberingHit> {
    if !work.contains('期') {
        return None;
    }
    static RE_BARE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_BARE, r"(?:^|[^0-9第])(\d{1,8})\s*期");
    for cap in re.captures_iter(work) {
        let m = cap.get(1).unwrap();
        let run = m.as_str();
        let season_digits = if run.len() > 4 {
            &run[run.len() - (run.len() - 4)..]
        } else if run.len() > 2 {
            continue;
        } else {
            run
        };
        let Ok(season) = season_digits.parse::<u32>() else {
            continue;
        };
        if !(1..=50).contains(&season) {
            continue;
        }
        let full = cap.get(0).unwrap();
        let period_end = full.end();
        let Some((episodes, o_start, o_end)) =
            find_other_episode_number(work, m.start(), period_end)
        else {
            continue;
        };
        let mut part = None;
        if let Some(ch) = work[period_end..].chars().next() {
            if ch == '上' {
                part = Some(1);
            } else if ch == '下' {
                part = Some(2);
            }
        }
        return Some(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes,
                explicit_season: true,
            },
            start: m.start().min(o_start),
            end: period_end.max(o_end),
            strength: HitStrength::Strong,
            extra_part: part,
        });
    }
    None
}

fn match_period(work: &str) -> Option<NumberingHit> {
    static RE_PERIOD: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_PERIOD, &format!(r"第\s*({CN_NUM})\s*期"));
    let cap = re.captures(work)?;
    let full = cap.get(0).unwrap();
    let nm = cap.get(1).unwrap();
    let number = parse_number_token(nm.as_str())?;
    let start = full.start();
    let end = full.end();
    // If there is another episode number in the filename, the N-th period marker is the season.
    let mut other = find_other_episode_number(work, start, end);
    // Handle upper/lower part suffix after the period marker.
    let mut part = None;
    let tail = &work[end..];
    if let Some(ch) = tail.chars().next() {
        if ch == '上' {
            part = Some(1);
        } else if ch == '下' {
            part = Some(2);
        }
    }
    if let Some((episodes, o_start, o_end)) = other.take() {
        let final_end = end.max(o_end);
        return Some(NumberingHit {
            numbering: Numbering::Season {
                season: number,
                episodes,
                explicit_season: true,
            },
            start: start.min(o_start),
            end: final_end,
            strength: HitStrength::Strong,
            extra_part: part,
        });
    }
    let final_end = if part.is_some() {
        end + tail.chars().next().map(|c| c.len_utf8()).unwrap_or(0)
    } else {
        end
    };
    Some(NumberingHit {
        numbering: Numbering::Running {
            episodes: vec![number],
        },
        start,
        end: final_end,
        strength: HitStrength::Strong,
        extra_part: part,
    })
}

fn find_other_episode_number(
    work: &str,
    _period_start: usize,
    period_end: usize,
) -> Option<(Vec<u32>, usize, usize)> {
    static RE_NUM: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_NUM, r"(?:^|[^A-Za-z0-9])(\d{1,4})(?:$|[^A-Za-z0-9])");
    for cap in re.captures_iter(work) {
        let nm = cap.get(1).unwrap();
        if nm.start() < period_end {
            continue;
        }
        let value = nm.as_str().parse::<u32>().ok()?;
        if is_year_number(value) || is_technical_number(value) {
            continue;
        }
        return Some((vec![value], nm.start(), nm.end()));
    }
    let matchers: [fn(&str) -> Option<NumberingHit>; 8] = [
        match_s_e,
        match_season_word,
        match_chinese_numbering_default,
        match_x_episode,
        match_ep_prefix,
        match_dash_episode,
        match_bracket_episode,
        match_trailing_zero_number,
    ];
    for matcher in matchers {
        if let Some(hit) = matcher(work) {
            if hit.start < period_end {
                continue;
            }
            let episodes = match &hit.numbering {
                Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
                    Some(episodes.clone())
                }
                Numbering::Special { number, .. } => number.map(|n| vec![n]),
                _ => None,
            };
            if let Some(episodes) = episodes {
                return Some((episodes, hit.start, hit.end));
            }
        }
    }
    None
}
fn match_trailing_zero_number(work: &str) -> Option<NumberingHit> {
    static RE_TRAIL: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_TRAIL, r"[\s._-](0\d{1,3})(?:v\d+)?(?:$|[^0-9A-Za-z])");
    for cap in re.captures_iter(work) {
        let nm = cap.get(1).unwrap();
        let full = cap.get(0).unwrap();
        let prefix = &work[..full.start()];
        if prefix.is_empty() {
            continue;
        }
        let value = nm.as_str().parse::<u32>().ok()?;
        let end = if work[nm.end()..].starts_with('v') || work[nm.end()..].starts_with('V') {
            let digits = work[nm.end() + 1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if digits > 0 {
                nm.end() + 1 + digits
            } else {
                nm.end()
            }
        } else {
            nm.end()
        };
        return Some(NumberingHit {
            numbering: Numbering::Running {
                episodes: vec![value],
            },
            start: nm.start(),
            end,
            strength: HitStrength::Weak,
            extra_part: None,
        });
    }
    None
}

fn tail_has_non_year_text(tail: &str) -> bool {
    let bytes = tail.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start == 4 {
                if let Ok(v) = tail[start..i].parse::<u32>() {
                    if is_year_number(v) {
                        continue;
                    }
                }
            }
            return true;
        }
        let ch = tail[i..].chars().next().unwrap();
        if ch.is_alphanumeric() && !ch.is_ascii_digit() {
            return true;
        }
        i += ch.len_utf8();
    }
    false
}

fn contains_year_hint(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
        {
            let v = (bytes[i] - b'0') as u32 * 1000
                + (bytes[i + 1] - b'0') as u32 * 100
                + (bytes[i + 2] - b'0') as u32 * 10
                + (bytes[i + 3] - b'0') as u32;
            if is_year_number(v) {
                return true;
            }
            i += 4;
            continue;
        }
        i += 1;
    }
    false
}

fn has_season_hint(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (b == b'S' || b == b's') && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            return true;
        }
        if matches!(b, b's' | b'S' | b'n' | b'N' | b'r' | b'R' | b't' | b'T') {
            let rb = &bytes[i..];
            if rb.len() >= 6 && rb[..6].eq_ignore_ascii_case(b"season") {
                return true;
            }
            if rb.len() >= 6 && rb[..6].eq_ignore_ascii_case(b"series") {
                return true;
            }
            if rb.len() >= 3 && rb[2] == b' ' {
                let tri = &rb[..2];
                if tri.eq_ignore_ascii_case(b"st")
                    || tri.eq_ignore_ascii_case(b"nd")
                    || tri.eq_ignore_ascii_case(b"rd")
                    || tri.eq_ignore_ascii_case(b"th")
                {
                    return true;
                }
            }
        }
        i += 1;
    }
    if bytes
        .iter()
        .any(|b| matches!(b, b'I' | b'i' | b'V' | b'v' | b'X' | b'x'))
    {
        for pat in [b"ii" as &[u8], b"iii", b"iv", b"vi", b"vii", b"viii", b"ix"] {
            if bytes.windows(pat.len()).enumerate().any(|(pos, w)| {
                w.eq_ignore_ascii_case(pat)
                    && (pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric())
                    && (pos + pat.len() == bytes.len()
                        || !bytes[pos + pat.len()].is_ascii_alphanumeric())
            }) {
                return true;
            }
        }
    }
    false
}

fn has_decimal_hint(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'.'
            && i > 0
            && bytes[i - 1].is_ascii_digit()
            && i + 1 < bytes.len()
            && bytes[i + 1].is_ascii_digit()
        {
            return true;
        }
    }
    false
}

fn match_attached_zero_episode(work: &str) -> Option<NumberingHit> {
    static RE_ATTACHED_ZERO: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_ATTACHED_ZERO,
        r"^(.*?)(0\d{1,3})(?:v\d+)?(?:$|[._ ]+[^0-9]+)$",
    );
    let cap = re.captures(work)?;
    let prefix = cap.get(1).unwrap();
    let digits = cap.get(2).unwrap();
    let p = prefix.as_str();
    if p.is_empty() {
        return None;
    }
    let last = p.chars().next_back()?;
    if last.is_ascii_alphanumeric() && last.is_ascii() {
        // Allow alphabetic titles ending directly in a zero-padded episode
        // number, but not paths that are just digits already.
        if !last.is_ascii_alphabetic() {
            return None;
        }
    }
    if matches!(
        last,
        ' ' | '.' | '_' | '-' | '/' | '#' | '[' | '(' | '（' | '【'
    ) {
        return None;
    }
    let value = digits.as_str().parse::<u32>().ok()?;
    if is_year_number(value) || is_technical_number(value) {
        return None;
    }
    Some(NumberingHit {
        numbering: Numbering::Running {
            episodes: vec![value],
        },
        start: digits.start(),
        end: work.len(),
        strength: HitStrength::Weak,
        extra_part: None,
    })
}

fn roman_value(c: char) -> Option<u32> {
    match c {
        'Ⅰ' | 'I' => Some(1),
        'Ⅱ' => Some(2),
        'Ⅲ' => Some(3),
        'Ⅳ' => Some(4),
        'Ⅴ' => Some(5),
        'Ⅵ' => Some(6),
        'Ⅶ' => Some(7),
        'Ⅷ' => Some(8),
        'Ⅸ' => Some(9),
        'Ⅹ' => Some(10),
        _ => None,
    }
}

fn detect_roman_season_only(work: &str) -> Option<(u32, usize, usize)> {
    static RE_UNICODE_ROMAN: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_UNICODE_ROMAN, r"[ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩ]");
    for m in re.find_iter(work) {
        let ch = m.as_str().chars().next()?;
        if let Some(v) = roman_value(ch) {
            return Some((v, m.start(), m.end()));
        }
    }
    // ASCII roman numerals are handled by the main season patterns when they
    // precede an episode marker; only treat the Unicode forms here.
    None
}

pub(crate) fn detect_numbering(work: &str) -> Option<NumberingHit> {
    detect_numbering_ctx(work, false)
}

pub(crate) fn detect_numbering_ctx(work: &str, allow_direct_cjk: bool) -> Option<NumberingHit> {
    let mut hit = detect_numbering_raw(work, allow_direct_cjk)?;
    if matches!(hit.numbering, Numbering::Running { .. }) {
        let season_cue = detect_season_only(work).or_else(|| detect_roman_season_only(work));
        if let Some((season, start, _end)) = season_cue {
            if start <= hit.start {
                if let Numbering::Running { episodes } = hit.numbering.clone() {
                    hit.numbering = Numbering::Season {
                        season,
                        episodes,
                        explicit_season: true,
                    };
                }
                hit.start = start;
            }
        }
    }
    Some(hit)
}

fn detect_numbering_raw(work: &str, allow_direct_cjk: bool) -> Option<NumberingHit> {
    if let Some(hit) = match_half_episode(work) {
        return Some(hit);
    }
    let bytes = work.as_bytes();
    let has_ascii_s = bytes.iter().any(|b| *b == b'S' || *b == b's');
    let has_ascii_e = bytes.iter().any(|b| *b == b'E' || *b == b'e');
    if has_ascii_s && has_ascii_e {
        if let Some(hit) = match_s_e(work) {
            return Some(hit);
        }
    }
    if has_season_hint(work) {
        if let Some(hit) = match_season_word(work) {
            return Some(hit);
        }
    }
    if let Some(hit) = match_range_label(work) {
        return Some(hit);
    }
    if let Some(hit) = match_n_of_m(work) {
        return Some(hit);
    }
    if contains_year_hint(work) || work.chars().filter(|c| c.is_ascii_digit()).count() >= 6 {
        if let Some(hit) = match_date(work) {
            return Some(hit);
        }
    }
    if work.contains('期') {
        if let Some(hit) = match_bare_season_period(work) {
            return Some(hit);
        }
    }
    let has_di_early = work.contains('第');
    if has_di_early && work.contains('期') {
        if let Some(hit) = match_period(work) {
            return Some(hit);
        }
    }
    // An explicit episode marker wins over a date embedded later in the name;
    // the date is stored separately as `air_date`.
    if has_ascii_e || contains_ascii_ci(work, "episode") {
        if let Some(hit) = match_ep_prefix(work) {
            return Some(hit);
        }
    }
    if work.contains('화') || work.contains('회') {
        if let Some(hit) = match_korean_episode(work) {
            return Some(hit);
        }
    }
    let has_di = work.contains('第');
    let has_cn_suffix = work
        .chars()
        .any(|c| matches!(c, '集' | '话' | '話' | '回' | '期'));
    if has_di && work.contains('期') {
        if let Some(hit) = match_period(work) {
            return Some(hit);
        }
    }
    if has_di || has_cn_suffix {
        if let Some(hit) = match_chinese_numbering(work, allow_direct_cjk) {
            return Some(hit);
        }
    }
    let has_x = bytes.iter().any(|b| *b == b'x' || *b == b'X');
    if has_x {
        if let Some(hit) = match_x_episode(work) {
            return Some(hit);
        }
    }
    if let Some(hit) = match_number_final_label(work) {
        return Some(hit);
    }
    let special_hint = work.contains('番')
        || work.contains('特')
        || work.contains("总集")
        || work.contains("先导")
        || work.contains("大结局")
        || work.contains("最终")
        || work.contains("最終")
        || work.contains("总决赛")
        || contains_ascii_ci(work, "ova")
        || contains_ascii_ci(work, "oad")
        || contains_ascii_ci(work, "sp")
        || has_decimal_hint(work);
    if special_hint {
        if let Some(hit) = match_bare_leading(work) {
            let tail = &work[hit.end..];
            if (tail.contains("大结局") || tail.contains("最终话") || tail.contains("最終話"))
                && !work[hit.end..].starts_with('.')
            {
                return Some(hit);
            }
        }
        if let Some(hit) = match_special(work) {
            return Some(hit);
        }
    }
    if has_ascii_e
        || work.contains('#')
        || contains_ascii_ci(work, "hd")
        || contains_ascii_ci(work, "episode")
    {
        if let Some(hit) = match_ep_prefix(work) {
            return Some(hit);
        }
    }
    if let Some(hit) = match_bare_leading(work) {
        return Some(hit);
    }
    let has_dash = work.contains('-') || work.contains('–') || work.contains('—');
    if has_dash {
        if let Some(hit) = match_dash_episode(work) {
            return Some(hit);
        }
        if let Some(hit) = match_bare_range(work) {
            return Some(hit);
        }
    }
    if work.contains('[') || work.contains('【') {
        if let Some(hit) = match_bracket_episode(work) {
            return Some(hit);
        }
    }
    let trail_zero_hint = bytes
        .windows(2)
        .any(|w| (matches!(w[0], b' ' | b'.' | b'_' | b'-')) && w[1] == b'0');
    if trail_zero_hint {
        if let Some(hit) = match_trailing_zero_number(work) {
            return Some(hit);
        }
    }
    if let Some(hit) = match_attached_zero_episode(work) {
        return Some(hit);
    }
    None
}

/// Apply a folder season cue to a numbering that has no explicit season.
pub(crate) fn apply_folder_season(numbering: Numbering, folder: Option<FolderSeason>) -> Numbering {
    let Some(folder) = folder else {
        return numbering;
    };
    match numbering {
        Numbering::Running { episodes } => match folder {
            FolderSeason::Regular(season) => Numbering::Season {
                season,
                episodes,
                explicit_season: true,
            },
            FolderSeason::Special => Numbering::Season {
                season: 0,
                episodes,
                explicit_season: true,
            },
        },
        Numbering::Date {
            season: None,
            year,
            month,
            day,
            part,
            issue,
        } => Numbering::Date {
            season: match folder {
                FolderSeason::Regular(s) => Some(s),
                FolderSeason::Special => Some(0),
            },
            year,
            month,
            day,
            part,
            issue,
        },
        other => other,
    }
}

/// Extract a folder season marker and remove it from a folder segment.
pub(crate) fn strip_folder_season(segment: &str) -> (Option<FolderSeason>, String) {
    static RE_SPECIAL: OnceLock<Regex> = OnceLock::new();
    static RE_SEASON: OnceLock<Regex> = OnceLock::new();
    static RE_S: OnceLock<Regex> = OnceLock::new();
    static RE_CN: OnceLock<Regex> = OnceLock::new();
    static RE_ND: OnceLock<Regex> = OnceLock::new();
    static RE_KO: OnceLock<Regex> = OnceLock::new();
    static RE_NQI: OnceLock<Regex> = OnceLock::new();
    static RE_ROMAN: OnceLock<Regex> = OnceLock::new();

    let special_re = re_cell(
        &RE_SPECIAL,
        r"(?i)(?:^|[^A-Za-z0-9])(specials?|sps?|特别篇|番外篇?|SP)(?:$|[^A-Za-z0-9])",
    );
    let mut season = None;
    let mut text = segment.to_owned();
    if let Some(m) = special_re.find(&text) {
        season = Some(FolderSeason::Special);
        let mut cleaned = String::with_capacity(text.len());
        cleaned.push_str(&text[..m.start()]);
        cleaned.push(' ');
        cleaned.push_str(&text[m.end()..]);
        text = cleaned;
    }
    if season.is_none() {
        let re_ko = re_cell(&RE_KO, r"시즌\s*(\d{1,2})");
        if let Some(cap) = re_ko.captures(&text) {
            if let Ok(n) = cap.get(1).unwrap().as_str().parse::<u32>() {
                season = Some(FolderSeason::Regular(n));
                let replaced = re_ko.replace_all(&text, " ").into_owned();
                text = replaced;
            }
        }
    }
    if season.is_none() {
        let re_roman = re_cell(&RE_ROMAN, r"[ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩ]");
        if let Some(m) = re_roman.find(&text) {
            if let Some(ch) = m.as_str().chars().next() {
                if let Some(n) = roman_value(ch) {
                    season = Some(FolderSeason::Regular(n));
                    let start = m.start();
                    let end = m.end();
                    text = format!("{} {}", &text[..start], &text[end..]);
                }
            }
        }
    }
    if season.is_none() {
        let re_season = re_cell(
            &RE_SEASON,
            r"(?i)(?:Season|Series|Book)[ ._-]*(one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|\d{1,2})(?:st|nd|rd|th)?",
        );
        if let Some(cap) = re_season.captures(&text) {
            if let Some(n) = cap
                .get(1)
                .and_then(|m| parse_english_season_word(m.as_str()))
            {
                season = Some(FolderSeason::Regular(n));
                text = re_season.replace_all(&text, " ").into_owned();
            }
        }
    }
    if season.is_none() {
        let re_nd = re_cell(&RE_ND, r"(?i)(\d{1,2})(?:st|nd|rd|th)[ ._-]+Season");
        if let Some(cap) = re_nd.captures(&text) {
            let n = cap.get(1).unwrap().as_str().parse::<u32>().unwrap_or(1);
            season = Some(FolderSeason::Regular(n));
            text = re_nd.replace_all(&text, " ").into_owned();
        }
    }
    if season.is_none() {
        let re_s = re_cell(&RE_S, r"(?i)(?:^|[^A-Za-z0-9])S(\d{1,2})(?:$|[^A-Za-z0-9])");
        if let Some(cap) = re_s.captures(&text) {
            let n = cap.get(1).unwrap().as_str().parse::<u32>().unwrap_or(1);
            let whole = cap.get(0).unwrap();
            let rest = &text[whole.end()..];
            if !(rest.starts_with('E') || rest.starts_with('e')) {
                season = Some(FolderSeason::Regular(n));
                let full = whole.as_str();
                let start = whole.start();
                let end = whole.end();
                if let Some(pos) = full.find('S').or_else(|| full.find('s')) {
                    let mstart = start + pos;
                    let mend = mstart + 1 + cap.get(1).unwrap().as_str().len();
                    text = format!("{} {}", &text[..mstart], &text[mend..]);
                } else {
                    text = format!("{} {}", &text[..start], &text[end..]);
                }
            }
        }
    }
    if season.is_none() {
        let re_cn = re_cell(&RE_CN, &format!(r"第\s*({CN_NUM})\s*季"));
        if let Some(cap) = re_cn.captures(&text) {
            if let Some(n) = cap.get(1).and_then(|m| parse_number_token(m.as_str())) {
                season = Some(FolderSeason::Regular(n));
                text = re_cn.replace_all(&text, " ").into_owned();
            }
        }
    }
    if season.is_none() {
        let re_cn2 = re_cell(
            &RE_CN,
            r"(?i)(?:^|[\s._-])([0-9零〇一二两三四五六七八九十百]{1,6})\s*季(?:$|[\s._-])",
        );
        if let Some(cap) = re_cn2.captures(&text) {
            if let Some(n) = cap.get(1).and_then(|m| parse_number_token(m.as_str())) {
                season = Some(FolderSeason::Regular(n));
                text = re_cn2.replace_all(&text, " ").into_owned();
            }
        }
    }
    if season.is_none() {
        // Bare `2期`/`某作 2期` folder is a season folder; `第N期` stays an issue marker.
        let trimmed = text.trim();
        let re_nqi = re_cell(&RE_NQI, r"^(.*?)(\d{1,2})\s*期$");
        if !trimmed.contains("第") {
            if let Some(cap) = re_nqi.captures(trimmed) {
                let prefix = cap.get(1).map(|m| m.as_str()).unwrap_or("").trim();
                let digits = cap.get(2).unwrap().as_str();
                if let Ok(n) = digits.parse::<u32>() {
                    let before = cap.get(1).unwrap().as_str();
                    let attached_ok = before.is_empty()
                        || before.ends_with([' ', '.', '_', '-'])
                        || before
                            .chars()
                            .next_back()
                            .is_some_and(|c| !c.is_ascii_digit());
                    if attached_ok && (1..=50).contains(&n) {
                        season = Some(FolderSeason::Regular(n));
                        text = if prefix.is_empty() {
                            String::new()
                        } else {
                            prefix.to_owned()
                        };
                    }
                }
            }
        }
    }
    (season, text)
}
