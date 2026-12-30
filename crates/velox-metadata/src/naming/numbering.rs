use std::sync::OnceLock;

use regex::Regex;

use super::tokens::{
    contains_ascii_ci, is_technical_number, is_year_number, parse_number_token, re_cell,
};
use super::Numbering;

mod dates;
mod episode;
mod hints;
mod seasons;
mod shared;
mod special;

pub(crate) use dates::*;
use episode::*;
pub(crate) use hints::*;
pub(crate) use seasons::*;
pub(crate) use shared::*;
use special::*;

const CN_NUM: &str = r"[0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]{1,6}";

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

fn match_language_numbering(work: &str) -> Option<NumberingHit> {
    let markers = crate::naming::language_markers::find_language_markers(work);
    let episode = markers.episode?;
    if let Some(season) = markers.season {
        let start = season.start.min(episode.start);
        let end = season.end.max(episode.end);
        return Some(NumberingHit {
            numbering: Numbering::Season {
                season: season.value,
                episodes: vec![episode.value],
                explicit_season: true,
            },
            start,
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    Some(NumberingHit {
        numbering: Numbering::Running {
            episodes: vec![episode.value],
        },
        start: episode.start,
        end: episode.end,
        strength: HitStrength::Strong,
        extra_part: None,
    })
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
    if let Some(hit) = match_language_numbering(work) {
        return Some(hit);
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
