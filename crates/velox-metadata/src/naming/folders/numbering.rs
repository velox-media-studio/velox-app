use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use super::*;

pub(super) fn apply_forced_numbering(
    hit: Option<NumberingHit>,
    forced_paren_episode: Option<u32>,
    stem: &str,
    work_num: &str,
    folder_season: Option<FolderSeason>,
) -> Option<NumberingHit> {
    let mut hit = hit;
    if hit.is_none() {
        if let Some(episode) = forced_paren_episode {
            let end_pos = work_num.len();
            hit = Some(NumberingHit {
                numbering: Numbering::Running {
                    episodes: vec![episode],
                },
                start: end_pos,
                end: end_pos,
                strength: HitStrength::Weak,
                extra_part: None,
            });
        }
    }
    if matches!(folder_season, Some(FolderSeason::Regular(_))) {
        let numeric_stem = stem.trim();
        let existing_episode = hit.as_ref().is_some_and(|h| {
            matches!(
                h.numbering,
                Numbering::Running { .. } | Numbering::Season { .. }
            )
        });
        if !existing_episode
            && !numeric_stem.is_empty()
            && numeric_stem.chars().all(|c| c.is_ascii_digit())
        {
            if let Ok(value) = numeric_stem.parse::<u32>() {
                if value > 0 {
                    hit = Some(NumberingHit {
                        numbering: Numbering::Running {
                            episodes: vec![value],
                        },
                        start: 0,
                        end: work_num.len(),
                        strength: HitStrength::Weak,
                        extra_part: None,
                    });
                }
            }
        }
    }
    hit
}

#[derive(Default)]
struct TrailingStats {
    totals: HashMap<String, usize>,
    counts: HashMap<String, HashMap<Vec<u32>, usize>>,
    self_entries: Vec<Option<(String, Vec<u32>)>>,
}

#[derive(Default)]
struct AttachedStats {
    totals: HashMap<String, usize>,
    counts: HashMap<String, HashMap<u32, usize>>,
    siblings: Vec<Option<(String, u32)>>,
    year_distinct_collection: bool,
}

#[derive(Default)]
pub(super) struct WeakSiblingCache {
    trailing: Option<TrailingStats>,
    attached: Option<AttachedStats>,
}

impl WeakSiblingCache {
    pub(super) fn new() -> Self {
        Self::default()
    }

    fn trailing_stats(&mut self, file_names: &[&str]) -> &TrailingStats {
        self.trailing.get_or_insert_with(|| {
            let mut stats = TrailingStats {
                self_entries: vec![None; file_names.len()],
                ..TrailingStats::default()
            };
            for (idx, other) in file_names.iter().enumerate() {
                let prepared = prepare_stem_for_weak(other);
                if let Some((eps, start, _)) = find_weak_trailing_number(&prepared) {
                    let key = title_fold_key(prepared[..start].trim());
                    *stats.totals.entry(key.clone()).or_insert(0) += 1;
                    *stats
                        .counts
                        .entry(key.clone())
                        .or_default()
                        .entry(eps.clone())
                        .or_insert(0) += 1;
                    stats.self_entries[idx] = Some((key, eps));
                }
            }
            stats
        })
    }

    fn attached_stats(
        &mut self,
        file_names: &[&str],
        folder_titles: &[ParsedTitle],
    ) -> &AttachedStats {
        self.attached.get_or_insert_with(|| {
            let clean_attached_stems: Vec<String> = file_names
                .iter()
                .map(|file| {
                    let raw = file_stem(file);
                    let no_emoji = strip_emoji(raw);
                    let fw = normalize_fullwidth(&no_emoji).into_owned();
                    let no_copy = strip_copy_markers(&fw).into_owned();
                    strip_trailing_language_completion(&no_copy)
                        .trim()
                        .to_owned()
                })
                .collect();
            let siblings: Vec<Option<(String, u32)>> = clean_attached_stems
                .iter()
                .map(|cleaned| {
                    attached_title_number(cleaned)
                        .or_else(|| folder_title_attached(cleaned, folder_titles))
                        .map(|(prefix, _, value, _, _)| (title_fold_key(&prefix), value))
                })
                .collect();
            let mut totals: HashMap<String, usize> = HashMap::new();
            let mut counts: HashMap<String, HashMap<u32, usize>> = HashMap::new();
            for sibling in siblings.iter().flatten() {
                let (key, value) = sibling;
                *totals.entry(key.clone()).or_insert(0) += 1;
                *counts
                    .entry(key.clone())
                    .or_default()
                    .entry(*value)
                    .or_insert(0) += 1;
            }
            static RE_YEAR: OnceLock<Regex> = OnceLock::new();
            let re = re_cell(&RE_YEAR, r"(?:19|20)\d{2}");
            let mut years: HashSet<u32> = HashSet::new();
            let mut all_have_year = !clean_attached_stems.is_empty();
            for stem in &clean_attached_stems {
                if let Some(m) = re.find(stem) {
                    if let Ok(y) = m.as_str().parse::<u32>() {
                        years.insert(y);
                        continue;
                    }
                }
                all_have_year = false;
            }
            AttachedStats {
                totals,
                counts,
                siblings,
                year_distinct_collection: all_have_year && years.len() >= 2,
            }
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn detect_weak_sibling_hit(
    stem: &str,
    work: &str,
    idx: usize,
    date_context: bool,
    path_year_dir: Option<u16>,
    folder_season: Option<FolderSeason>,
    folder_titles: &[ParsedTitle],
    folder_title_keys: &[String],
    path_is_movie: bool,
    path_is_series: bool,
    folder_says_episode_count: bool,
    cache: &mut WeakSiblingCache,
    file_names: &[&str],
) -> Option<NumberingHit> {
    let mut hit = None;
    if let Some(year_dir) = path_year_dir {
        if date_context {
            let md_source = if stem.len() > 4 {
                trim_trailing_noise_for_extra(stem)
            } else {
                stem
            };
            if let Some((month, day, start, end)) = detect_mmdd(md_source, year_dir) {
                let mut numbering = Numbering::Date {
                    season: None,
                    year: year_dir,
                    month,
                    day,
                    part: None,
                    issue: detect_issue(work),
                };
                numbering = apply_folder_season(numbering, folder_season);
                hit = Some(NumberingHit {
                    numbering,
                    start,
                    end,
                    strength: HitStrength::Weak,
                    extra_part: None,
                });
            }
        }
    }
    if hit.is_none() {
        if let Some((episodes, marker_start, marker_end)) = find_weak_trailing_number(work) {
            let value = episodes.first().copied().unwrap_or(0);
            let prefix_key = title_fold_key(work[..marker_start].trim());
            let folder_match = folder_title_keys.contains(&prefix_key);
            let sep_char = work[marker_start..].chars().next();
            let sep_is_dot = sep_char == Some('.') || sep_char == Some('_');
            let mut sibling_match = false;
            if !folder_match {
                let stats = cache.trailing_stats(file_names);
                let total = stats.totals.get(&prefix_key).copied().unwrap_or(0);
                let same = stats
                    .counts
                    .get(&prefix_key)
                    .and_then(|counts| counts.get(&episodes))
                    .copied()
                    .unwrap_or(0);
                let diff = total.saturating_sub(same);
                sibling_match = if diff == 0 {
                    false
                } else if diff > 1 {
                    true
                } else {
                    !stats.self_entries[idx]
                        .as_ref()
                        .is_some_and(|(key, eps)| *key == prefix_key && *eps != episodes)
                };
            }
            let dot_anime_number =
                sep_is_dot && ((100..=1999).contains(&value) || find_release_start(work).is_some());
            if folder_match || sibling_match || dot_anime_number {
                hit = Some(NumberingHit {
                    numbering: Numbering::Running { episodes },
                    start: marker_start,
                    end: marker_end,
                    strength: HitStrength::Weak,
                    extra_part: None,
                });
            }
        }
    }
    if hit.is_none() && !path_is_movie {
        let year_distinct_collection = cache
            .attached_stats(file_names, folder_titles)
            .year_distinct_collection;
        if !year_distinct_collection {
            if let Some((prefix, digits, value, cstart, cend)) =
                attached_title_number(work).or_else(|| folder_title_attached(work, folder_titles))
            {
                let prefix_key = title_fold_key(&prefix);
                let stats = cache.attached_stats(file_names, folder_titles);
                let total = stats.totals.get(&prefix_key).copied().unwrap_or(0);
                let same = stats
                    .counts
                    .get(&prefix_key)
                    .and_then(|counts| counts.get(&value))
                    .copied()
                    .unwrap_or(0);
                let diff = total.saturating_sub(same);
                let sibling_diff = if diff == 0 {
                    false
                } else if diff > 1 {
                    true
                } else {
                    !stats.siblings[idx]
                        .as_ref()
                        .is_some_and(|(key, seen)| *key == prefix_key && *seen != value)
                };
                let folder_match = folder_title_keys.contains(&prefix_key);
                let zero_padded = digits.len() >= 2 && digits.starts_with('0');
                if sibling_diff
                    || (folder_match && zero_padded)
                    || folder_says_episode_count
                    || path_is_series
                {
                    hit = Some(NumberingHit {
                        numbering: Numbering::Running {
                            episodes: vec![value],
                        },
                        start: cstart,
                        end: cend,
                        strength: HitStrength::Weak,
                        extra_part: None,
                    });
                }
            }
        }
    }
    hit
}
