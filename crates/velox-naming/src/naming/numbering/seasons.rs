use super::*;
use std::sync::OnceLock;

use regex::Regex;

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
    if let Some(marker) = crate::naming::language_markers::find_season_markers(work)
        .into_iter()
        .next()
    {
        return Some((marker.value, marker.start, marker.end));
    }
    static RE_KO_SEASON: OnceLock<Regex> = OnceLock::new();
    let re_ko = re_cell(&RE_KO_SEASON, r"시즌\s*(\d{1,2})");
    if work.is_ascii() {
        return None;
    }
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
    if !work.contains('季') {
        return None;
    }
    let re_cn = RE_CN.get_or_init(|| {
        Regex::new(&format!(r"第?\s*({CN_NUM})\s*季")).expect("valid naming regex")
    });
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

pub(crate) fn match_bare_season_period(work: &str) -> Option<NumberingHit> {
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

pub(crate) fn match_period(work: &str) -> Option<NumberingHit> {
    if !work.contains('期') {
        return None;
    }
    static RE_PERIOD: OnceLock<Regex> = OnceLock::new();
    let re = RE_PERIOD
        .get_or_init(|| Regex::new(&format!(r"第\s*({CN_NUM})\s*期")).expect("valid naming regex"));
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

pub(crate) fn find_other_episode_number(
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
pub(crate) fn match_trailing_zero_number(work: &str) -> Option<NumberingHit> {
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
