use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use super::*;

pub(super) fn series_folder_year_is_title(
    year: u16,
    file_names: &[&str],
    path_is_series: bool,
    path_is_movie: bool,
    path_is_variety: bool,
    wrapped: bool,
    release_pack: bool,
) -> bool {
    let mut ambiguous =
        path_is_series && !path_is_movie && !path_is_variety && !wrapped && !release_pack;
    if ambiguous {
        let file_has_folder_year = {
            static RE_YEAR_B: OnceLock<Regex> = OnceLock::new();
            let re = re_cell(&RE_YEAR_B, r"(?:^|[^0-9])((?:19|20)\d{2})(?:$|[^0-9])");
            file_names.iter().any(|f| {
                let raw = file_stem(f);
                let no_emoji = strip_emoji(raw);
                let normalized = normalize_fullwidth(&no_emoji);
                re.captures_iter(normalized.as_ref()).any(|cap| {
                    cap.get(1)
                        .and_then(|m| m.as_str().parse::<u16>().ok())
                        .is_some_and(|y| y == year)
                })
            })
        };
        let file_has_series_detail = file_names.iter().any(|f| {
            static RE_SE: OnceLock<Regex> = OnceLock::new();
            let se_re = re_cell(&RE_SE, r"(?i)S\d{1,2}[ ._-]?E\d{1,4}");
            let raw = file_stem(f);
            let no_emoji = strip_emoji(raw);
            let normalized = normalize_fullwidth(&no_emoji);
            let no_copy = strip_copy_markers(normalized.as_ref());
            let cleaned = clean_trailing_suffixes(no_copy.as_ref());
            let stem = cleaned.as_ref();
            let release = detect_release(stem);
            let has_release = release.resolution.is_some()
                || !release.hdr.is_empty()
                || release.source.is_some()
                || release.video_codec.is_some()
                || !release.audio.is_empty()
                || release.release_group.is_some()
                || !release.subtitle_languages.is_empty();
            if has_release {
                return true;
            }
            if let Some(m) = se_re.find(stem) {
                let tail = stem[m.end()..].trim_matches([' ', '.', '_', '-']);
                !tail.is_empty()
            } else {
                false
            }
        });
        ambiguous = file_has_folder_year && file_has_series_detail;
    }
    ambiguous
}

pub(super) type CollectionCandidates = Vec<Option<(u32, usize, usize)>>;
pub(super) type PreparedFileGroups = (CollectionCandidates, Vec<bool>, Vec<bool>, bool);

pub(super) fn prepare_file_groups(file_names: &[&str], path_is_movie: bool) -> PreparedFileGroups {
    // Detect leading collection indices before per-file analysis. When
    // several siblings share this shape with distinct indices, strip them;
    // a lone candidate keeps the stripped form as an alternate title.
    let collection_candidates: CollectionCandidates = file_names
        .iter()
        .map(|file| find_collection_index_candidate(file_stem(file)))
        .collect();
    let mut collection_group_strip = vec![false; file_names.len()];
    {
        let distinct: HashSet<u32> = collection_candidates
            .iter()
            .flatten()
            .map(|candidate| candidate.0)
            .collect();
        if distinct.len() >= 2 {
            for i in 0..file_names.len() {
                if collection_candidates[i].is_some() {
                    collection_group_strip[i] = true;
                }
            }
        }
    }

    let serial_strip = if path_is_movie {
        let serial_matches: Vec<Option<(u32, usize, String)>> = file_names
            .iter()
            .map(|file| {
                let raw = file_stem(file);
                let no_emoji = strip_emoji(raw);
                let stem = normalize_fullwidth(&no_emoji);
                leading_serial_parts(&stem).map(|(idx, end)| {
                    let rest_key = title_fold_key(stem[end..].trim());
                    (idx, end, rest_key)
                })
            })
            .collect();
        let distinct_rest: HashSet<&str> = serial_matches
            .iter()
            .flatten()
            .map(|m| m.2.as_str())
            .collect();
        if distinct_rest.len() >= 2 {
            serial_matches.iter().map(|m| m.is_some()).collect()
        } else {
            vec![false; file_names.len()]
        }
    } else {
        vec![false; file_names.len()]
    };
    let direct_cjk_allow = !path_is_movie
        && file_names
            .iter()
            .filter(|f| has_direct_cjk_episode(f))
            .count()
            >= 2;

    (
        collection_candidates,
        collection_group_strip,
        serial_strip,
        direct_cjk_allow,
    )
}

pub(super) fn build_folder_title_keys(
    folder_titles: &[ParsedTitle],
    folder_year_titles: &[(String, u16)],
) -> Vec<String> {
    let mut folder_title_keys: Vec<String> = folder_titles
        .iter()
        .map(|t| title_fold_key(&t.text))
        .collect();
    for (base, y) in folder_year_titles {
        folder_title_keys.push(title_fold_key(&format!("{base} {y}")));
    }

    folder_title_keys
}

pub(super) fn compute_date_context(
    segments: &[&str],
    folder_year: Option<u16>,
    file_names: &[&str],
) -> bool {
    let date_context = segments.iter().any(|seg| {
        seg.contains("综艺")
            || seg.contains("脱口秀")
            || seg.contains("真人秀")
            || contains_ascii_ci(seg, "variety")
            || contains_ascii_ci(seg, "talkshow")
    }) || folder_year.is_some()
        || {
            let mut date_like = 0usize;
            for f in file_names {
                let st = file_stem(f);
                if !has_date_like_digits(st) {
                    continue;
                }
                if detect_full_date(st).is_some() || detect_short_date(st).is_some() {
                    date_like += 1;
                    if date_like >= 2 {
                        break;
                    }
                }
            }
            date_like >= 2
        };

    date_context
}

pub(super) fn prepare_part_state(
    file_names: &[&str],
    folder_season: Option<FolderSeason>,
) -> (Option<String>, bool, Vec<Option<u32>>) {
    let folder_season_digits = match folder_season {
        Some(FolderSeason::Regular(s)) => Some(s.to_string()),
        _ => None,
    };
    let folder_has_middle = file_names.iter().any(|f| f.contains('中'));
    let parts: Vec<Option<u32>> = vec![None; file_names.len()];
    (folder_season_digits, folder_has_middle, parts)
}

pub(super) fn append_collection_alt_titles(
    own_titles: &mut Vec<String>,
    title_region: &str,
    single_collection_candidate: bool,
    hit: Option<&NumberingHit>,
) {
    if !single_collection_candidate || hit.is_some() {
        return;
    }
    if let Some(end) = collection_index_end(title_region) {
        let alt_region = &title_region[end..];
        let alt = super::extract_titles_from_region(alt_region);
        let mut insert_at = 1.min(own_titles.len());
        for t in alt.titles {
            let key = lowercase_key(&t);
            if own_titles.iter().all(|x| lowercase_key(x) != key) {
                let pos = insert_at.min(own_titles.len());
                own_titles.insert(pos, t);
                insert_at = pos + 1;
            }
        }
    }
}

pub(super) fn insert_alt_title(own_titles: &mut Vec<String>, alt: &str) {
    if own_titles
        .iter()
        .all(|x| lowercase_key(x) != lowercase_key(alt))
    {
        let pos = 1.min(own_titles.len());
        own_titles.insert(pos, alt.to_owned());
    }
}

pub(super) fn resolve_protected_prefix(
    work: &str,
    folder_prefix_index: &[(String, String)],
    fallback_keys: &crate::naming::folder_prefix::FallbackPrefixIndex,
) -> Option<(usize, Option<String>)> {
    if let Some((end, title)) =
        crate::naming::folder_prefix::match_folder_prefix(work, folder_prefix_index)
    {
        Some((end, Some(title)))
    } else {
        crate::naming::folder_prefix::match_fallback_prefix(work, fallback_keys)
            .map(|end| (end, None))
    }
}

pub(super) fn rewrite_folder_derived_titles(
    own_titles: &mut Vec<String>,
    folder_base_title: Option<&(String, u32)>,
    folder_season_digits: Option<&String>,
    folder_title_keys: &[String],
) {
    if let Some((base, season_n)) = folder_base_title {
        let base_key = title_fold_key(base);
        let mut rewritten = Vec::with_capacity(own_titles.len());
        for t in own_titles.drain(..) {
            let trimmed = t.trim();
            let suffix_digits: String = trimmed
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            let candidate_base = trimmed[..trimmed.len() - suffix_digits.len()]
                .trim_end_matches([' ', '-', '.', '_', '·']);
            if suffix_digits == season_n.to_string() && title_fold_key(candidate_base) == base_key {
                rewritten.push(base.clone());
            } else {
                rewritten.push(t);
            }
        }
        *own_titles = rewritten;
    }
    if let Some(s_digits) = folder_season_digits {
        if own_titles
            .iter()
            .any(|t| t.trim().ends_with(s_digits.as_str()))
        {
            let mut rewritten = Vec::with_capacity(own_titles.len());
            for t in own_titles.drain(..) {
                let trimmed = t.trim();
                let mut stripped = None;
                if let Some(base) = trimmed.strip_suffix(s_digits.as_str()) {
                    let base_trim = base.trim_end_matches([' ', '-', '.', '_', '·']);
                    if !base_trim.is_empty()
                        && folder_title_keys.contains(&title_fold_key(base_trim))
                    {
                        stripped = Some(base_trim.to_owned());
                    }
                }
                rewritten.push(stripped.unwrap_or(t));
            }
            *own_titles = rewritten;
        }
    }
}

pub(super) fn apply_year_in_title(
    own_titles: &mut Vec<String>,
    title_region: &str,
    extracted_year: Option<u16>,
    folder_year_titles: &[(String, u16)],
    folder_titles: &[ParsedTitle],
) -> bool {
    let mut year_in_title = false;
    if is_bilingual(own_titles) {
        return false;
    }
    if let (Some(own_first), Some(y)) = (own_titles.first().cloned(), extracted_year) {
        let own_key = title_fold_key(&own_first);
        let year_follows_phrase = year_is_title_phrase(title_region, y);
        for (folder_base, fy) in folder_year_titles {
            if *fy == y && title_fold_key(folder_base) == own_key && year_follows_phrase {
                let combined = format!("{folder_base} {fy}");
                if own_titles
                    .iter()
                    .all(|t| title_fold_key(t) != title_fold_key(&combined))
                {
                    own_titles.insert(0, combined);
                }
                year_in_title = true;
                break;
            }
        }
        if !year_in_title && year_follows_phrase {
            let combined = format!("{own_first} {y}");
            if folder_titles
                .iter()
                .any(|ft| title_fold_key(&ft.text) == title_fold_key(&combined))
            {
                if own_titles
                    .iter()
                    .all(|t| title_fold_key(t) != title_fold_key(&combined))
                {
                    own_titles.insert(0, combined);
                }
                year_in_title = true;
            }
        }
    }
    year_in_title
}

pub(super) fn has_release_info(release: &ReleaseInfo) -> bool {
    release.resolution.is_some()
        || !release.hdr.is_empty()
        || release.source.is_some()
        || release.video_codec.is_some()
        || !release.audio.is_empty()
        || release.release_group.is_some()
        || !release.subtitle_languages.is_empty()
}

pub(super) fn period_title_cue_start(work: &str) -> Option<usize> {
    if !work.contains('期') {
        return None;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"第\s*[0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]{1,6}\s*期",
    );
    re.find(work).map(|m| m.start())
}

pub(super) fn leading_bracket_title_match(
    stem: &str,
    folder_title_keys: &[String],
) -> Option<(String, usize)> {
    let trimmed_start = stem.len() - stem.trim_start().len();
    let rest = &stem[trimmed_start..];
    let first = rest.chars().next()?;
    let (open, close) = match first {
        '[' => ('[', ']'),
        '【' => ('【', '】'),
        _ => return None,
    };
    let _ = open;
    let close_idx = rest.find(close)?;
    let content = &rest[first.len_utf8()..close_idx];
    let trimmed_content = content.trim();
    if trimmed_content.is_empty()
        || !folder_title_keys
            .iter()
            .any(|key| folded_key_eq(trimmed_content, key))
    {
        return None;
    }
    let after = &rest[close_idx + close.len_utf8()..];
    {
        static RE_YEAR: OnceLock<Regex> = OnceLock::new();
        static RE_DATE: OnceLock<Regex> = OnceLock::new();
        let year_re = re_cell(&RE_YEAR, r"(?:19|20)\d{2}(?:$|[^0-9])");
        let date_re = re_cell(
            &RE_DATE,
            r"(?:19|20)\d{2}(?:[-/年]\d{1,2}[-/月]\d{1,2}|[0-1]\d[0-3]\d)",
        );
        if year_re.is_match(after) && !date_re.is_match(after) {
            return None;
        }
    }
    let prefix = content.trim();
    let new_stem = if after.is_empty() {
        format!("{}{}", &stem[..trimmed_start], prefix)
    } else {
        format!("{}{} {}", &stem[..trimmed_start], prefix, after)
    };
    let prefix_end = trimmed_start + prefix.len();
    Some((new_stem, prefix_end))
}

pub(super) fn folded_key_eq(text: &str, key: &str) -> bool {
    let mut key_chars = key.chars();
    for ch in text.chars() {
        if ch == '&' {
            for expected in "and".chars() {
                if key_chars.next() != Some(expected) {
                    return false;
                }
            }
        } else if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                if key_chars.next() != Some(lc) {
                    return false;
                }
            }
        }
    }
    key_chars.next().is_none()
}

pub(super) fn isolated_nonstandard_title(
    folder: &str,
    file: &str,
    title_key_counts: &HashMap<String, usize>,
    media: &ParsedMedia,
) -> bool {
    if !matches!(media.kind, ParsedKind::Movie | ParsedKind::Episode)
        || media.numbering != Numbering::None
    {
        return false;
    }
    let Some(title) = media.titles.first().map(|t| t.text.as_str()) else {
        return false;
    };
    let title_key = crate::naming::folder_prefix::fold_key(title);
    if title_key.is_empty() {
        return false;
    }
    if title_key_counts.get(&title_key).copied().unwrap_or(0) > 1 {
        return false;
    }
    if folder.split('/').any(|seg| {
        let key = crate::naming::folder_prefix::fold_key(seg.trim());
        !key.is_empty() && key.contains(&title_key)
    }) {
        return false;
    }
    !has_standard_naming_format(file, media)
}

fn has_standard_naming_format(file: &str, media: &ParsedMedia) -> bool {
    let raw = file_stem(file);
    let no_emoji = strip_emoji(raw);
    let fw = normalize_fullwidth(&no_emoji);
    let stem = fw.as_ref();
    if media.numbering != Numbering::None {
        return true;
    }
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();
    let year_re = re_cell(&RE_YEAR, r"(?:^|[^0-9])((?:19|20)\d{2})(?:$|[^0-9])");
    for cap in year_re.captures_iter(stem) {
        if let Some(m) = cap.get(1) {
            if m.as_str()
                .parse::<u32>()
                .ok()
                .is_some_and(crate::naming::tokens::is_year_number)
            {
                return true;
            }
        }
    }
    let release = detect_release(stem);
    if release.resolution.is_some()
        || !release.hdr.is_empty()
        || release.source.is_some()
        || release.video_codec.is_some()
        || !release.audio.is_empty()
        || release.release_group.is_some()
        || !release.subtitle_languages.is_empty()
    {
        return true;
    }
    let trimmed = stem.trim_start();
    trimmed.starts_with('[') || trimmed.starts_with('【')
}
