use super::*;
use std::sync::OnceLock;

use regex::Regex;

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
    if !work.contains('期') {
        return None;
    }
    static RE_ISSUE: OnceLock<Regex> = OnceLock::new();
    let re = RE_ISSUE
        .get_or_init(|| Regex::new(&format!(r"第\s*({CN_NUM})\s*期")).expect("valid naming regex"));
    let cap = re.captures(work)?;
    let number = parse_number_token(cap.get(1)?.as_str())?;
    let full = cap.get(0)?;
    Some((number, full.start(), full.end()))
}

pub(crate) fn detect_issue(work: &str) -> Option<u32> {
    detect_issue_pos(work).map(|(n, _, _)| n)
}

pub(crate) fn match_date(work: &str) -> Option<NumberingHit> {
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

/// `0315期`: four digits that read as a month and a day, marked as an
/// episode. `第315期` counts issues and is not one.
pub(crate) fn detect_mmdd_marker(work: &str) -> Option<(u8, u8, usize, usize)> {
    if !work.contains('期') {
        return None;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"(?:^|[^0-9第\s])\s*(\d{4})(\s*期)");
    for cap in re.captures_iter(work) {
        let digits = cap.get(1).unwrap();
        let month = digits.as_str()[..2].parse::<u32>().ok()?;
        let day = digits.as_str()[2..].parse::<u32>().ok()?;
        if !valid_calendar_date(2024, month, day)
            || work[..digits.start()].trim_end().ends_with('第')
        {
            continue;
        }
        let end = cap.get(2).unwrap().end();
        return Some((month as u8, day as u8, digits.start(), end));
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
