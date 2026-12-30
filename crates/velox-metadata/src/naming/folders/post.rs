use super::*;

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
                if !maybe_year {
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
        let mut group_keys: Vec<String> = Vec::new();
        for s in &shapes {
            if !s.prefix_key.is_empty() && !group_keys.contains(&s.prefix_key) {
                group_keys.push(s.prefix_key.clone());
            }
        }
        for key in group_keys {
            let group: Vec<&Shape> = shapes.iter().filter(|s| s.prefix_key == key).collect();
            if group.len() < 2 || !folder_key.contains(&key) {
                continue;
            }
            let mut years: Vec<u16> = Vec::new();
            for s in &group {
                if !years.contains(&s.year) {
                    years.push(s.year);
                }
            }
            if years.len() < 2 {
                continue;
            }
            for s in group {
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

    // Folder-level evidence: if non-extra files carry several distinct
    // explicit titles, the parent folder is a collection/category rather
    // than the work title.
    let mut distinct_own_keys: Vec<String> = Vec::new();
    let mut file_has_year_vec: Vec<bool> = Vec::with_capacity(analyses.len());
    for a in &analyses {
        let has_year = a.own_year.is_some() && a.own_titles.len() > 1;
        file_has_year_vec.push(has_year);
        if a.camcorder || a.extra.is_some() || a.provisional_kind == ProvisionalKind::Unknown {
            continue;
        }
        if let Some(t) = a.own_titles.first() {
            let key = collection_title_key(t);
            let matches_folder = folder_titles
                .iter()
                .any(|ft| title_fold_key(&ft.text) == key);
            if !key.is_empty() && !matches_folder && !distinct_own_keys.contains(&key) {
                distinct_own_keys.push(key);
            }
        }
    }
    let folder_is_collection = distinct_own_keys.len() >= 2;
    let folder_loose_parsed: Vec<ParsedTitle> = folder_loose_titles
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
            folder_titles,
            MergeFlags {
                is_extra: a.extra.is_some(),
                folder_is_collection,
                file_has_year: file_has_year_vec.get(idx).copied().unwrap_or(false),
                preserve_file_case: a.preserve_file_case,
            },
            &a.loose_titles,
            &folder_loose_parsed,
        );
        let first_title = a.media.titles.first().map(|t| t.text.clone());
        let suspicious = first_title.as_deref().is_some_and(|t| {
            if crate::naming::round6::is_pure_numeric_title(t) && a.own_year.is_some() {
                false
            } else {
                crate::naming::round6::is_suspicious_title(t)
            }
        });
        if suspicious {
            let first_key = first_title
                .as_deref()
                .map(lowercase_key)
                .unwrap_or_default();
            let usable = if folder_is_collection {
                None
            } else {
                folder_titles
                    .iter()
                    .find(|ft| {
                        let text = ft.text.trim();
                        !text.is_empty()
                            && !crate::naming::round6::is_suspicious_title(text)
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
            } else {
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
                if !crate::naming::round6::title_keys_contain(first, &ft.text)
                    && !crate::naming::round6::is_suspicious_title(&ft.text)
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
        let mut years = Vec::new();
        let mut title_keys = Vec::new();
        let mut any_explicit_number = false;
        for a in &analyses {
            if a.camcorder || a.extra.is_some() {
                continue;
            }
            if let Some(y) = a.own_year {
                if !years.contains(&y) {
                    years.push(y);
                }
            }
            if let Some(t) = a.own_titles.first() {
                let key = lowercase_key(t);
                if !title_keys.contains(&key) {
                    title_keys.push(key);
                }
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
            let any_date = relevant
                .iter()
                .any(|&i| matches!(analyses[i].media.numbering, Numbering::Date { .. }));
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
                    Numbering::None | Numbering::Season { .. } | Numbering::Date { .. } => true,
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
        let candidate_group = all_three_digit
            && western_style
            && all_latin
            && (starts_small || has_gap_between_hundreds);
        if candidate_group {
            static RE_EXPLICIT_SEASON: OnceLock<Regex> = OnceLock::new();
            let explicit_re = re_cell(
                &RE_EXPLICIT_SEASON,
                r"(?i)(?:^|[^A-Za-z0-9])(?:S\d{1,2}|Season|Series|\d{1,2}x\d{1,2}|第\s*[0-9零〇一二两三四五六七八九十百]+\s*季)",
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
                && crate::naming::round6::has_episode_number(&a.media.numbering)
        })
        .count();
    let most_files_numbered = regular_count >= 2 && numbered_count * 2 > regular_count;

    // Finalize kinds, confidence and display names.
    let mut results = Vec::with_capacity(analyses.len());
    for mut a in analyses {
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
                        Numbering::Date { .. } | Numbering::Special { .. } => true,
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
                        if !movie_marker && !own_year_distinct {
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
        if most_files_numbered
            && a.extra.is_none()
            && a.media.numbering == Numbering::None
            && !matches!(a.media.kind, ParsedKind::Unknown)
            && a.media.confidence == Confidence::High
        {
            a.media.confidence = Confidence::Medium;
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
        let mut distinct = Vec::new();
        for candidate in collection_candidates.iter().flatten() {
            if !distinct.contains(&candidate.0) {
                distinct.push(candidate.0);
            }
        }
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
        let mut distinct_rest: Vec<&str> = Vec::new();
        for m in serial_matches.iter().flatten() {
            if !distinct_rest.contains(&m.2.as_str()) {
                distinct_rest.push(m.2.as_str());
            }
        }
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
    fallback_keys: &[String],
) -> Option<(usize, Option<String>)> {
    if let Some((end, title)) =
        crate::naming::round6::match_folder_prefix(work, folder_prefix_index)
    {
        Some((end, Some(title)))
    } else {
        crate::naming::round6::match_fallback_prefix(work, fallback_keys).map(|end| (end, None))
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

pub(super) type AttachedCache = (Vec<Option<(String, u32)>>, bool);

pub(super) fn period_title_cue_start(work: &str) -> Option<usize> {
    if !work.contains('期') {
        return None;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"第\s*[0-9零〇一二两三四五六七八九十百]{1,6}\s*期");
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
