use std::collections::{HashMap, HashSet};

use super::*;

use super::post_support::*;

pub(super) struct Analysis {
    pub(super) media: ParsedMedia,
    pub(super) stem: String,
    pub(super) camcorder: bool,
    pub(super) extra: Option<ExtraKind>,
    pub(super) own_titles: Vec<String>,
    pub(super) loose_titles: Vec<String>,
    pub(super) own_year: Option<u16>,
    pub(super) hit: Option<NumberingHit>,
    pub(super) group_inferred: bool,
    pub(super) provisional_kind: ProvisionalKind,
    pub(super) has_release_info: bool,
    pub(super) force_low_confidence: bool,
    pub(super) cap_medium_confidence: bool,
    pub(super) preserve_file_case: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProvisionalKind {
    Movie,
    Episode,
    Unknown,
}

pub(super) struct PostContext<'a> {
    pub(super) folder: &'a str,
    pub(super) segments: &'a [&'a str],
    pub(super) file_names: &'a [&'a str],
    pub(super) kind: FolderKind,
    pub(super) path_is_series: bool,
    pub(super) path_is_movie: bool,
    pub(super) folder_season: Option<FolderSeason>,
    pub(super) folder_titles: &'a [ParsedTitle],
    pub(super) folder_loose_titles: &'a [(usize, String)],
    pub(super) folder_title_keys: &'a [String],
}

pub(super) fn post_process(mut analyses: Vec<Analysis>, ctx: &PostContext<'_>) -> Vec<ParsedMedia> {
    let PostContext {
        folder,
        segments,
        file_names,
        kind,
        path_is_series,
        path_is_movie,
        folder_season,
        folder_titles,
        folder_loose_titles,
        folder_title_keys,
    } = ctx;
    let kind = *kind;
    let path_is_series = *path_is_series;
    let path_is_movie = *path_is_movie;
    let folder_season = *folder_season;
    // Person collections: a file whose prefix repeats its immediate folder
    // name (`Director/Person/Person.-.Film.2003`) uses the second half as title
    // under director/actor collections; otherwise the second half is an alternate.
    if segments.len() >= 2 {
        let folder_seg = segments[segments.len() - 1].trim();
        let parent_seg = segments[segments.len() - 2].trim();
        let person_parent = is_person_collection_folder(parent_seg);
        for a in analyses.iter_mut() {
            if a.camcorder || a.extra.is_some() || folder_seg.is_empty() {
                continue;
            }
            let stem = a.stem.trim();
            let Some(prefix) = stem.get(..folder_seg.len()) else {
                continue;
            };
            if !prefix.eq_ignore_ascii_case(folder_seg) {
                continue;
            }
            let rest_raw = &stem[folder_seg.len()..];
            let rest = rest_raw.trim_start_matches(|c: char| {
                matches!(c, ' ' | '\t' | '.' | '_' | '-' | '–' | '—' | '·')
            });
            if rest.is_empty() {
                continue;
            }
            if crate::naming::numbering::detect_numbering(rest).is_some() {
                continue;
            }
            let extracted = extract_titles_from_region(rest);
            if extracted.year.is_none() || extracted.titles.is_empty() {
                continue;
            }
            if person_parent {
                a.own_titles = extracted.titles;
                if a.media.year.is_none() {
                    a.media.year = extracted.year;
                }
                a.own_year = extracted.year.or(a.own_year);
            } else {
                for t in extracted.titles {
                    let key = title_fold_key(&t);
                    if a.own_titles
                        .iter()
                        .all(|existing| title_fold_key(existing) != key)
                    {
                        a.own_titles.push(t);
                    }
                }
            }
        }
    }

    // Person/year/title movie collections: same prefix with different years
    // and the prefix appears in the folder name.
    {
        struct Shape {
            idx: usize,
            prefix_key: String,
            year: u16,
            rest: String,
        }
        static RE_PERSON: OnceLock<Regex> = OnceLock::new();
        let re = re_cell(&RE_PERSON, r"^(.+?)[\s._-]+((?:19|20)\d{2})[\s._-]+(.+)$");
        let mut shapes: Vec<Shape> = Vec::new();
        if file_names.len() >= 2 {
            for (idx, a) in analyses.iter().enumerate() {
                if a.camcorder || a.extra.is_some() {
                    continue;
                }
                let stem = a.stem.trim();
                let bytes = stem.as_bytes();
                let maybe_year = bytes.windows(4).any(|w| {
                    ((w[0] == b'1' && w[1] == b'9') || (w[0] == b'2' && w[1] == b'0'))
                        && w[2].is_ascii_digit()
                        && w[3].is_ascii_digit()
                });
                // The month and day after a full date's year are no title.
                if !maybe_year || crate::naming::numbering::detect_full_date(stem).is_some() {
                    continue;
                }
                let Some(cap) = re.captures(stem) else {
                    continue;
                };
                let prefix = cap.get(1).unwrap().as_str().trim();
                let year = cap.get(2).unwrap().as_str().parse::<u16>().unwrap_or(0);
                let rest = cap.get(3).unwrap().as_str().trim();
                if prefix.is_empty() || rest.is_empty() || year == 0 {
                    continue;
                }
                shapes.push(Shape {
                    idx,
                    prefix_key: title_fold_key(prefix),
                    year,
                    rest: rest.to_owned(),
                });
            }
        }
        let folder_key = title_fold_key(folder);
        let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
        for (pos, s) in shapes.iter().enumerate() {
            if !s.prefix_key.is_empty() {
                groups.entry(s.prefix_key.clone()).or_default().push(pos);
            }
        }
        for (key, group_idx) in groups {
            if group_idx.len() < 2 || !folder_key.contains(&key) {
                continue;
            }
            let mut years: HashSet<u16> = HashSet::new();
            for &pos in &group_idx {
                years.insert(shapes[pos].year);
            }
            if years.len() < 2 {
                continue;
            }
            for &pos in &group_idx {
                let s = &shapes[pos];
                if crate::naming::numbering::detect_numbering(&s.rest).is_some() {
                    continue;
                }
                let extracted = extract_titles_from_region(&s.rest);
                if !extracted.titles.is_empty() {
                    analyses[s.idx].own_titles = extracted.titles;
                }
            }
        }
    }

    apply_folder_code(&mut analyses, ctx);
    apply_date_notes(&mut analyses, folder_titles);
    apply_numbered_titles(&mut analyses, ctx);
    apply_subtitled_parts(&mut analyses, ctx);

    // Folder-level evidence: if non-extra files carry several distinct
    // explicit titles, the parent folder is a collection/category rather
    // than the work title.
    let mut distinct_own_keys: HashSet<String> = HashSet::new();
    let mut file_has_year_vec: Vec<bool> = Vec::with_capacity(analyses.len());
    for a in &analyses {
        let has_year = a.own_year.is_some() && a.own_titles.len() > 1;
        file_has_year_vec.push(has_year);
        if a.camcorder || a.extra.is_some() || a.provisional_kind == ProvisionalKind::Unknown {
            continue;
        }
        if let Some(t) = a.own_titles.first() {
            if crate::naming::titles::is_marker_only_text(t) {
                continue;
            }
            let key = collection_title_key(t);
            let matches_folder = folder_titles
                .iter()
                .any(|ft| title_fold_key(&ft.text) == key);
            if !key.is_empty() && !matches_folder {
                distinct_own_keys.insert(key);
            }
        }
    }
    let folder_is_collection = distinct_own_keys.len() >= 2;
    let category_work_keys: Vec<String> = analyses
        .iter()
        .filter(|a| {
            !a.camcorder && a.extra.is_none() && a.provisional_kind != ProvisionalKind::Unknown
        })
        .filter_map(|a| a.own_titles.first())
        .filter(|t| {
            !crate::naming::titles::is_marker_only_text(t)
                && !crate::naming::title_checks::is_suspicious_title(t)
        })
        .map(|t| collection_title_key(t))
        .filter(|k| !k.is_empty())
        .collect::<Vec<_>>();
    let mut category_keys_unique = category_work_keys;
    category_keys_unique.sort();
    category_keys_unique.dedup();
    let folder_is_category = category_keys_unique.len() >= 3;
    let effective_folder_titles: Vec<ParsedTitle> = folder_titles
        .iter()
        .filter(|t| !(folder_is_category && matches!(t.origin, TitleOrigin::Folder(1))))
        .cloned()
        .collect();
    let effective_folder_loose: Vec<(usize, String)> = folder_loose_titles
        .iter()
        .filter(|(depth, _)| !(folder_is_category && *depth == 1))
        .cloned()
        .collect();
    let folder_loose_parsed: Vec<ParsedTitle> = effective_folder_loose
        .iter()
        .map(|(_, text)| ParsedTitle {
            text: text.clone(),
            script: crate::naming::tokens::classify_script(text),
            origin: TitleOrigin::Loose,
        })
        .collect();
    for (idx, a) in analyses.iter_mut().enumerate() {
        if a.camcorder {
            continue;
        }
        a.media.titles = merge_titles(
            &a.own_titles,
            &effective_folder_titles,
            MergeFlags {
                is_extra: a.extra.is_some(),
                folder_is_collection,
                file_has_year: file_has_year_vec.get(idx).copied().unwrap_or(false),
                preserve_file_case: a.preserve_file_case,
            },
            &a.loose_titles,
            &folder_loose_parsed,
        );
        drop_year_from_bilingual(&mut a.media);
        let first_title = a.media.titles.first().map(|t| t.text.clone());
        let suspicious = first_title.as_deref().is_some_and(|t| {
            if crate::naming::title_checks::is_pure_numeric_title(t) && a.own_year.is_some() {
                false
            } else {
                crate::naming::title_checks::is_suspicious_title(t)
            }
        });
        let marker_only = first_title
            .as_deref()
            .is_some_and(crate::naming::titles::is_marker_only_text);
        if suspicious || marker_only {
            let first_key = first_title
                .as_deref()
                .map(lowercase_key)
                .unwrap_or_default();
            let usable = if folder_is_collection {
                None
            } else {
                effective_folder_titles
                    .iter()
                    .find(|ft| {
                        let text = ft.text.trim();
                        !text.is_empty()
                            && !crate::naming::titles::is_marker_only_text(text)
                            && lowercase_key(text) != first_key
                    })
                    .cloned()
            };
            if let Some(ft) = usable {
                if let Some(pos) = a
                    .media
                    .titles
                    .iter()
                    .position(|t| lowercase_key(&t.text) == lowercase_key(&ft.text))
                {
                    let moved = a.media.titles.remove(pos);
                    a.media.titles.insert(0, moved);
                } else {
                    a.media.titles.insert(0, ft);
                }
            } else if suspicious {
                a.force_low_confidence = true;
            }
        }
        if a.extra.is_none() && !folder_is_collection && !a.has_release_info && a.own_year.is_none()
        {
            let own_first = a
                .own_titles
                .first()
                .map(|s| s.as_str())
                .or_else(|| a.media.titles.first().map(|t| t.text.as_str()));
            if let (Some(first), Some(ft)) = (own_first, folder_titles.first()) {
                if !crate::naming::title_checks::title_keys_contain(first, &ft.text)
                    && !crate::naming::title_checks::is_suspicious_title(&ft.text)
                {
                    a.cap_medium_confidence = true;
                }
            }
        }
        if let Some(first) = a.media.titles.first() {
            a.media.display_name = first.text.clone();
        }
    }

    // Rule 2: sibling files with different titles and different years are a
    // movie collection, not a series.
    let mut is_collection = false;
    if kind != FolderKind::Show {
        let mut years = HashSet::new();
        let mut title_keys = HashSet::new();
        let mut any_explicit_number = false;
        for a in &analyses {
            if a.camcorder || a.extra.is_some() {
                continue;
            }
            if let Some(y) = a.own_year {
                years.insert(y);
            }
            if let Some(t) = a.own_titles.first() {
                let key = lowercase_key(t);
                title_keys.insert(key);
            }
            if a.hit
                .as_ref()
                .is_some_and(|h| h.strength == HitStrength::Strong)
                && !matches!(
                    a.hit.as_ref().map(|h| &h.numbering),
                    Some(Numbering::Special { .. })
                )
            {
                any_explicit_number = true;
            }
        }
        if years.len() >= 2 && title_keys.len() >= 2 && !any_explicit_number {
            is_collection = true;
        }
    }

    // Rule 1: token-by-token sibling comparison for episode numbers.
    if !is_collection && kind != FolderKind::Movie {
        let relevant: Vec<usize> = analyses
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                !a.camcorder && a.extra.is_none() && a.provisional_kind != ProvisionalKind::Unknown
            })
            .map(|(i, _)| i)
            .collect();
        let needs_group_numbers = relevant.iter().any(|&ri| {
            let a = &analyses[ri];
            a.media.numbering == Numbering::None
                || a.hit
                    .as_ref()
                    .is_some_and(|h| h.strength == HitStrength::Weak)
        });
        if relevant.len() >= 2 && needs_group_numbers {
            let token_lists: Vec<Vec<String>> = relevant
                .iter()
                .map(|&i| comparison_tokens(&analyses[i].stem))
                .collect();
            let same_len = token_lists.iter().all(|t| t.len() == token_lists[0].len());
            let any_date = relevant.iter().any(|&i| {
                matches!(
                    analyses[i].media.numbering,
                    Numbering::Date { .. } | Numbering::MonthDay { .. }
                )
            });
            if same_len && !any_date && !token_lists[0].is_empty() {
                let len = token_lists[0].len();
                let mut varying: Vec<usize> = Vec::new();
                for idx in 0..len {
                    let first = &token_lists[0][idx];
                    if token_lists.iter().any(|t| &t[idx] != first) {
                        varying.push(idx);
                    }
                }
                if !varying.is_empty() {
                    let mut ok = true;
                    let mut episode_columns: Vec<Vec<u32>> = Vec::new();
                    for &idx in &varying {
                        let mut column = Vec::new();
                        let mut all_episode = true;
                        for t in &token_lists {
                            let token = &t[idx];
                            match parse_episode_like_token(token) {
                                Some(v) if !is_year_number(v) && !is_technical_number(v) => {
                                    column.push(v);
                                }
                                _ => {
                                    all_episode = false;
                                    break;
                                }
                            }
                        }
                        if all_episode {
                            let part_column = relevant
                                .iter()
                                .zip(column.iter())
                                .all(|(&ri, &v)| analyses[ri].media.part == Some(v));
                            if part_column && analyses[relevant[0]].media.part.is_some() {
                                ok = false;
                                break;
                            }
                            episode_columns.push(column);
                        } else if !token_lists
                            .iter()
                            .all(|t| is_technical_variation_token(&t[idx]))
                        {
                            ok = false;
                            break;
                        }
                    }
                    if ok && !episode_columns.is_empty() {
                        let values: Vec<u32> = episode_columns[0].clone();
                        let mut distinct = values.clone();
                        distinct.sort_unstable();
                        distinct.dedup();
                        if distinct.len() >= 2 {
                            for (pos, &ri) in relevant.iter().enumerate() {
                                let ep = values[pos];
                                let a = &mut analyses[ri];
                                let existing_none = a.media.numbering == Numbering::None;
                                let existing_weak = a
                                    .hit
                                    .as_ref()
                                    .is_some_and(|h| h.strength == HitStrength::Weak);
                                if existing_none || existing_weak {
                                    let mut numbering = if existing_none {
                                        Numbering::Running { episodes: vec![ep] }
                                    } else {
                                        a.media.numbering.clone()
                                    };
                                    numbering = apply_folder_season(numbering, folder_season);
                                    a.media.numbering = numbering;
                                    a.group_inferred = true;
                                    if a.media.kind == ParsedKind::Unknown {
                                        a.media.kind = ParsedKind::Episode;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Final-episode markers without a number: when siblings form 1..=n they
    // become the next episode with low confidence, otherwise they stay a
    // Special with the original label.
    {
        let final_labels = ["最終話", "最终话", "大结局"];
        let is_final = |a: &Analysis| {
            matches!(
                &a.media.numbering,
                Numbering::Special { label, .. } if final_labels.contains(&label.as_str())
            )
        };
        if analyses.iter().any(is_final) {
            let mut eps: Vec<u32> = Vec::new();
            for a in analyses
                .iter()
                .filter(|a| !is_final(a) && a.extra.is_none() && !a.camcorder)
            {
                match &a.media.numbering {
                    Numbering::Running { episodes } | Numbering::Season { episodes, .. } => {
                        eps.extend(episodes.iter().copied());
                    }
                    _ => {}
                }
            }
            eps.sort_unstable();
            eps.dedup();
            let contiguous =
                !eps.is_empty() && eps.iter().enumerate().all(|(idx, v)| *v == idx as u32 + 1);
            if contiguous {
                let next = eps.len() as u32 + 1;
                for a in analyses.iter_mut().filter(|a| is_final(a)) {
                    a.media.numbering = match folder_season {
                        Some(FolderSeason::Regular(season)) => Numbering::Season {
                            season,
                            episodes: vec![next],
                            explicit_season: true,
                        },
                        Some(FolderSeason::Special) => Numbering::Season {
                            season: 0,
                            episodes: vec![next],
                            explicit_season: true,
                        },
                        None => Numbering::Running {
                            episodes: vec![next],
                        },
                    };
                    a.force_low_confidence = true;
                }
            }
        }
    }

    if let Some(FolderSeason::Regular(season)) = folder_season {
        split_compact_numbers(&mut analyses, season);
    }

    // English series using 101/102-style three-digit numbers: split into
    // season/episode when the whole folder uses three-digit numbers, no other
    // season cue is present, and the naming looks like a Western series.
    if folder_season.is_none() && kind != FolderKind::Movie {
        let values: Vec<(usize, u32)> = analyses
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                if a.camcorder || a.extra.is_some() {
                    return None;
                }
                match &a.media.numbering {
                    Numbering::Running { episodes } if episodes.len() == 1 => {
                        let v = episodes[0];
                        if (100..=999).contains(&v) {
                            Some((i, v))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            })
            .collect();
        let all_three_digit = values.len() >= 2
            && analyses.iter().all(|a| {
                if a.camcorder || a.extra.is_some() {
                    return true;
                }
                match &a.media.numbering {
                    Numbering::Running { episodes } if episodes.len() == 1 => {
                        (100..=999).contains(&episodes[0])
                    }
                    Numbering::None
                    | Numbering::Season { .. }
                    | Numbering::Date { .. }
                    | Numbering::MonthDay { .. } => true,
                    _ => false,
                }
            });
        static RE_SOURCE_TAG: OnceLock<Regex> = OnceLock::new();
        let source_re = re_cell(
            &RE_SOURCE_TAG,
            r"(?i)(?:^|[._\s-])(?:HDTV|WEB-?DL|WEBRip|Blu-?Ray|BDRip|DVDRip|AMZN|NF|HULU|DSNP|ATVP|REMUX|x264|x265|H\.?264|H\.?265|HEVC)(?:$|[._\s-])",
        );
        let western_style = analyses.iter().all(|a| {
            if a.camcorder || a.extra.is_some() {
                return true;
            }
            let stem = a.stem.as_str();
            let has_sep = stem.contains('.') || stem.contains('_');
            has_sep || source_re.is_match(stem)
        });
        let all_latin = analyses.iter().all(|a| {
            a.camcorder || a.extra.is_some() || {
                let t = a
                    .media
                    .titles
                    .first()
                    .map(|x| x.text.as_str())
                    .or_else(|| a.own_titles.first().map(|x| x.as_str()))
                    .unwrap_or("");
                !has_cjk(t)
            }
        });
        let mut groups: Vec<(u32, u32)> = Vec::new();
        for &(_, v) in &values {
            let h = v / 100;
            let r = v % 100;
            if let Some(entry) = groups.iter_mut().find(|(hh, _)| *hh == h) {
                entry.1 = entry.1.min(r);
            } else {
                groups.push((h, r));
            }
        }
        let starts_small = !groups.is_empty() && groups.iter().all(|(_, r)| (1..=3).contains(r));
        let sorted_hundreds: Vec<u32> = {
            let mut hs: Vec<u32> = groups.iter().map(|(h, _)| *h).collect();
            hs.sort_unstable();
            hs
        };
        let has_gap_between_hundreds =
            sorted_hundreds.len() >= 2 && sorted_hundreds.windows(2).any(|w| w[1] > w[0] + 1);
        let title_has_digit = analyses.iter().any(|a| {
            !a.camcorder
                && a.extra.is_none()
                && a.media
                    .titles
                    .first()
                    .is_some_and(|t| t.text.chars().any(|c| c.is_ascii_digit()))
        });
        let folder_is_anime = folder.split('/').any(|seg| {
            let lower = seg.trim().to_ascii_lowercase();
            matches!(
                lower.as_str(),
                "动漫" | "动画" | "番剧" | "日番" | "新番" | "anime" | "日漫"
            )
        });
        let candidate_group = all_three_digit
            && western_style
            && all_latin
            && (starts_small || has_gap_between_hundreds || (title_has_digit && !folder_is_anime));
        if candidate_group {
            static RE_EXPLICIT_SEASON: OnceLock<Regex> = OnceLock::new();
            let explicit_re = re_cell(
                &RE_EXPLICIT_SEASON,
                r"(?i)(?:^|[^A-Za-z0-9])(?:S\d{1,2}|Season|Series|\d{1,2}x\d{1,2}|第\s*[0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]+\s*季)",
            );
            let has_explicit_season = analyses.iter().any(|a| explicit_re.is_match(&a.stem));
            if !has_explicit_season {
                for (i, v) in values {
                    let a = &mut analyses[i];
                    a.media.numbering = Numbering::Season {
                        season: v / 100,
                        episodes: vec![v % 100],
                        explicit_season: true,
                    };
                    let suffix = format!("{v}");
                    for t in &mut a.media.titles {
                        if let Some(stripped) = t.text.strip_suffix(&format!(" {suffix}")) {
                            let trimmed = stripped.trim_end().to_owned();
                            if !trimmed.is_empty() {
                                t.text = trimmed;
                            }
                        } else if let Some(stripped) = t.text.strip_suffix(&format!(".{suffix}")) {
                            let trimmed = stripped.trim_end().to_owned();
                            if !trimmed.is_empty() {
                                t.text = trimmed;
                            }
                        } else if let Some(stripped) = t.text.strip_suffix(&format!("_{suffix}")) {
                            let trimmed = stripped.trim_end().to_owned();
                            if !trimmed.is_empty() {
                                t.text = trimmed;
                            }
                        }
                    }
                    if let Some(first) = a.media.titles.first_mut() {
                        if let Some(folder_match) = folder_titles
                            .iter()
                            .find(|ft| title_fold_key(&ft.text) == title_fold_key(&first.text))
                        {
                            first.text = folder_match.text.clone();
                            first.origin = folder_match.origin.clone();
                        }
                        a.media.display_name = first.text.clone();
                    }
                }
            }
        }
    }

    let regular_count = analyses
        .iter()
        .filter(|a| !a.camcorder && a.extra.is_none())
        .count();
    let numbered_count = analyses
        .iter()
        .filter(|a| {
            !a.camcorder
                && a.extra.is_none()
                && crate::naming::title_checks::has_episode_number(&a.media.numbering)
        })
        .count();
    let most_files_numbered = regular_count >= 2 && numbered_count * 2 > regular_count;

    let mut title_key_counts: HashMap<String, usize> = HashMap::new();
    for a in &analyses {
        if !a.camcorder && a.media.numbering == Numbering::None {
            if let Some(t) = a.media.titles.first() {
                *title_key_counts.entry(title_fold_key(&t.text)).or_insert(0) += 1;
            }
        }
    }

    let sections = section_count(file_names);
    let lone_film_category = main_video_count(&analyses, file_names) == 1
        && folder_season.is_none()
        && segments.iter().any(|s| is_mixed_category(s))
        && !segments
            .iter()
            .any(|s| is_series_category(s) && !is_mixed_category(s));

    // Finalize kinds, confidence and display names.
    let mut results = Vec::with_capacity(analyses.len());
    for (idx, mut a) in analyses.into_iter().enumerate() {
        if a.camcorder {
            results.push(a.media);
            continue;
        }
        if a.extra.is_some() {
            a.media.kind = ParsedKind::Extra(a.extra.unwrap_or(ExtraKind::Other));
        } else {
            let has_numbering = a.media.numbering != Numbering::None;
            match kind {
                FolderKind::Movie => {
                    if !matches!(a.media.kind, ParsedKind::Movie) {
                        a.media.kind = ParsedKind::Movie;
                    }
                    a.media.numbering = Numbering::None;
                    a.media.episode_title = None;
                }
                FolderKind::Show => {
                    if matches!(a.media.kind, ParsedKind::Movie) {
                        // Show folders never yield movies. Without a number
                        // the file becomes Unknown (specials keep Special).
                        if !has_numbering {
                            a.media.kind = ParsedKind::Unknown;
                            a.media.numbering = Numbering::None;
                        } else {
                            a.media.kind = ParsedKind::Episode;
                        }
                    } else if matches!(a.media.kind, ParsedKind::Unknown) && has_numbering {
                        a.media.kind = ParsedKind::Episode;
                    }
                }
                FolderKind::Auto => {
                    if has_numbering {
                        a.media.kind = ParsedKind::Episode;
                    } else if matches!(a.media.kind, ParsedKind::Unknown) {
                        if a.media.titles.is_empty() {
                            a.media.kind = ParsedKind::Unknown;
                        } else {
                            a.media.kind = ParsedKind::Movie;
                        }
                    }
                    let has_real_numbering = match &a.media.numbering {
                        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
                            !episodes.is_empty()
                        }
                        Numbering::Date { .. }
                        | Numbering::MonthDay { .. }
                        | Numbering::Special { .. } => true,
                        Numbering::None => false,
                    };
                    if !has_real_numbering && path_is_series && !path_is_movie {
                        let own_title_key = a
                            .own_titles
                            .first()
                            .map(|t| title_fold_key(t))
                            .unwrap_or_default();
                        let movie_marker = file_says_movie(&a.stem);
                        let own_year_distinct = a.own_year.is_some()
                            && !own_title_key.is_empty()
                            && !folder_title_keys.contains(&own_title_key);
                        if lone_film_category {
                            // A documentary or cartoon folder also holds films.
                            a.cap_medium_confidence = true;
                        } else if !movie_marker && !own_year_distinct {
                            a.media.kind = ParsedKind::Episode;
                            a.media.numbering = Numbering::None;
                            a.force_low_confidence = true;
                        }
                    }
                }
            }
        }
        // Confidence.
        a.media.confidence = if a.force_low_confidence {
            Confidence::Low
        } else {
            match &a.media.kind {
                ParsedKind::Movie => {
                    if !a.media.titles.is_empty() && a.media.year.is_some() {
                        Confidence::High
                    } else if !a.media.titles.is_empty() && a.has_release_info {
                        Confidence::Medium
                    } else {
                        Confidence::Low
                    }
                }
                ParsedKind::Episode => {
                    if a.group_inferred
                        && a.hit
                            .as_ref()
                            .is_none_or(|h| h.strength == HitStrength::Weak)
                    {
                        Confidence::Medium
                    } else if let Some(h) = &a.hit {
                        match h.strength {
                            HitStrength::Strong => Confidence::High,
                            HitStrength::Weak => Confidence::Medium,
                        }
                    } else if a.media.numbering != Numbering::None {
                        Confidence::Medium
                    } else {
                        Confidence::Low
                    }
                }
                ParsedKind::Extra(_) | ParsedKind::Disc => {
                    if a.media.titles.is_empty() {
                        Confidence::Low
                    } else {
                        Confidence::Medium
                    }
                }
                ParsedKind::Unknown => Confidence::Low,
            }
        };
        if a.cap_medium_confidence && a.media.confidence == Confidence::High {
            a.media.confidence = Confidence::Medium;
        }
        if a.media.confidence != Confidence::Low
            && isolated_nonstandard_title(folder, file_names[idx], &title_key_counts, &a.media)
        {
            a.media.confidence = Confidence::Low;
        }
        if most_files_numbered
            && a.extra.is_none()
            && a.media.numbering == Numbering::None
            && !matches!(a.media.kind, ParsedKind::Unknown)
            && a.media.confidence == Confidence::High
        {
            a.media.confidence = Confidence::Medium;
        }
        if a.force_low_confidence || is_guessed_number(file_names[idx], sections, segments) {
            a.media.confidence = Confidence::Low;
        }
        // Added after the confidence: it must not make the guess look better.
        if a.media.year.is_none() && a.media.kind == ParsedKind::Movie {
            a.media.year = year_before_chinese(&a.stem);
        }
        if a.media.display_name.is_empty() {
            a.media.display_name = fallback_display_name(&a.stem);
        }
        if !matches!(a.media.kind, ParsedKind::Unknown) && a.media.titles.is_empty() {
            let fallback = fallback_display_name(&a.stem);
            a.media.titles = parsed_titles(vec![fallback.clone()], TitleOrigin::File);
            a.media.display_name = fallback;
        }
        results.push(a.media);
    }
    results
}
