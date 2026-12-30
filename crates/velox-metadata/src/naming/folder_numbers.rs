use std::sync::OnceLock;

use regex::Regex;

use super::folder_prefix::{clean_probe_stem, simple_stem};
use super::numbering::{
    apply_folder_season, detect_short_date, DateHit, FolderSeason, HitStrength, NumberingHit,
};
use super::tokens::{is_year_number, re_cell};
use super::Numbering;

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
    let re8 = re_cell(
        &RE_8,
        r"^((?:19|20)\d{2})(?:(\d{2})(\d{2})|[-./_](\d{1,2})[-./_](\d{1,2}))",
    );
    if let Some(cap) = re8.captures(work) {
        let full = cap.get(0)?;
        let next_char = work[full.end()..].chars().next();
        let next_is_digit = next_char.is_some_and(|c| c.is_ascii_digit());
        let next_is_episode_suffix =
            next_char.is_some_and(|c| matches!(c, '期' | '集' | '话' | '話' | '回'));
        if !next_is_digit && !next_is_episode_suffix {
            let y = cap.get(1)?.as_str().parse::<u32>().ok()?;
            let m = cap
                .get(2)
                .or_else(|| cap.get(4))?
                .as_str()
                .parse::<u32>()
                .ok()?;
            let d = cap
                .get(3)
                .or_else(|| cap.get(5))?
                .as_str()
                .parse::<u32>()
                .ok()?;
            if is_year_number(y) && valid_calendar_date(y, m, d) {
                return Some(DateHit {
                    year: y as u16,
                    month: m as u8,
                    day: d as u8,
                    start: 0,
                    end: full.end(),
                });
            }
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

/// Match a filename that is just a broadcast date plus an optional marker.
pub(crate) fn pure_date_file(stem: &str) -> Option<(DateHit, Option<String>)> {
    let hit = detect_leading_date(stem)?;
    let rest = stem[hit.end..]
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | '．' | '－')
        })
        .trim();
    if rest.is_empty() {
        return Some((hit, None));
    }
    for marker in ["加更版", "纯享版", "会员版", "先导片"] {
        if rest == marker {
            return Some((hit, Some(marker.to_owned())));
        }
    }
    if rest == "期" {
        return Some((hit, None));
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

pub(crate) fn apply_ep_prefix_short_date(
    hit: Option<NumberingHit>,
    work_num: &str,
    part: Option<u32>,
    folder_season: Option<FolderSeason>,
) -> Option<NumberingHit> {
    let mut hit = hit?;
    // A full date is matched first and only knows `第N期` as an issue number.
    if let Numbering::Date { issue, .. } = &mut hit.numbering {
        if issue.is_none() {
            if let Some((number, start)) = marked_issue(work_num) {
                *issue = Some(number);
                // The marker is not part of the title either.
                hit.start = hit.start.min(start);
            }
        }
    }
    if let Numbering::Running { episodes } = &hit.numbering {
        // `E01.240106` is a drama episode with its air date. A count in the
        // hundreds, `EP` or `第N期` is the running issue of a dated show.
        let spelled = work_num.get(hit.start..).is_some_and(|rest| {
            rest.starts_with('第') || rest.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("EP"))
        });
        if episodes.len() == 1
            && marked_issue(work_num).map(|m| m.0) == Some(episodes[0])
            && (spelled || episodes[0] >= 100)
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

/// The number of an `E601`, `EP.601` or `第601期` marker.
fn marked_issue(work: &str) -> Option<(u32, usize)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)(?:(?:^|[^A-Za-z0-9])((?:EP?|Episode)[ ._-]{0,2}(\d{1,4}))|(第\s*(\d{1,4})\s*期))(?:$|[^A-Za-z0-9])",
    );
    let cap = re.captures(work)?;
    let marker = cap.get(1).or_else(|| cap.get(3))?;
    let number = cap.get(2).or_else(|| cap.get(4))?;
    Some((number.as_str().parse().ok()?, marker.start()))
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
