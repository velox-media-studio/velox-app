use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use velox_model::library::FolderKind;

use super::numbering::{
    apply_folder_season, detect_full_date, detect_issue, detect_mmdd, detect_mmdd_marker,
    detect_month_day, detect_numbering_ctx, detect_short_date, FolderSeason, HitStrength,
    NumberingHit,
};
use super::release::{detect_release, find_release_start};
use super::titles::{
    clean_episode_title, detect_edition as detect_edition_title, extract_titles_from_region,
    fallback_display_name, is_generic_filename_title, loose_title_candidates, parse_folder_segment,
    parsed_titles, split_title_candidates, strip_annotations, strip_final_season_marker,
    strip_ids_and_edition, strip_leading_groups, strip_stereo_tags, title_case_if_all_lower,
};
use super::tokens::{
    comparison_tokens, contains_ascii_ci, is_camcorder_or_garbage, is_cjk_ideograph, is_emoji,
    is_technical_number, is_year_number, lowercase_key, normalize_fullwidth,
    parse_episode_like_token, re_cell, strip_copy_markers, strip_emoji,
};
use super::{
    Confidence, ExtraKind, Numbering, ParsedKind, ParsedMedia, ParsedTitle, ReleaseInfo,
    TitleOrigin,
};

mod disc;
mod helpers;
mod numbering;
mod paren;
mod shapes;

use disc::*;
use helpers::*;
use numbering::*;
use paren::*;
use shapes::*;
mod post;
mod post_support;

use post::*;
use post_support::*;

pub(crate) fn is_movie_path(folder: &str) -> bool {
    folder.split('/').any(is_movie_category)
}

pub(crate) fn parse_folder_impl(
    folder: &str,
    file_names: &[&str],
    kind: FolderKind,
) -> Vec<ParsedMedia> {
    if file_names.is_empty() {
        return Vec::new();
    }
    let segments: Vec<&str> = folder
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let path_is_movie = kind == FolderKind::Movie || segments.iter().any(|s| is_movie_category(s));
    let path_is_series = kind == FolderKind::Show || segments.iter().any(|s| is_series_category(s));
    let path_year_dir: Option<u16> = segments.iter().find_map(|seg| {
        let t = seg.trim();
        if t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()) {
            t.parse::<u16>().ok().filter(|y| is_year_number(*y as u32))
        } else {
            None
        }
    });
    let qualified_movie_year = qualified_year_dir(&segments);
    let path_is_variety = segments.iter().any(|seg| {
        seg.contains("综艺")
            || seg.contains("脱口秀")
            || seg.contains("真人秀")
            || contains_ascii_ci(seg, "variety")
            || contains_ascii_ci(seg, "talkshow")
    });
    let path_miniseries_raw = segments.iter().any(|seg| {
        contains_ascii_ci(seg, "miniseries")
            || seg.contains("迷你剧")
            || contains_ascii_ci(seg, "limited series")
    });

    let disc_ctx = detect_disc(&segments);
    if let Some(ctx) = disc_ctx {
        return file_names
            .iter()
            .map(|file| {
                let stem = file_stem(file);
                let mut media = ParsedMedia {
                    kind: ParsedKind::Disc,
                    titles: ctx.titles.clone(),
                    year: ctx.year,
                    air_date: None,
                    final_season: false,
                    numbering: Numbering::None,
                    episode_title: None,
                    part: None,
                    edition: ctx.edition.clone(),
                    ids: Default::default(),
                    release: ctx.release.clone(),
                    confidence: if ctx.titles.is_empty() {
                        Confidence::Low
                    } else {
                        Confidence::Medium
                    },
                    display_name: ctx
                        .titles
                        .first()
                        .map(|t| t.text.clone())
                        .unwrap_or_else(|| fallback_display_name(stem)),
                };
                if media.display_name.is_empty() {
                    media.display_name = fallback_display_name(stem);
                }
                media
            })
            .collect();
    }

    let folder_extra = detect_extra_folder(&segments);
    let mut folder_season: Option<FolderSeason> = None;
    let mut folder_titles: Vec<ParsedTitle> = Vec::new();
    let mut folder_work_titles: Vec<String> = Vec::new();
    let mut folder_year: Option<u16> = qualified_movie_year;
    let mut folder_wrapped_year: Option<u16> = None;
    let mut folder_year_titles: Vec<(String, u16)> = Vec::new();
    let mut folder_edition: Option<String> = None;
    let mut folder_loose_titles: Vec<(usize, String)> = Vec::new();
    let mut folder_miniseries = path_miniseries_raw;
    let mut folder_final_season = false;
    let mut folder_ids = super::ExternalIds::default();
    let mut folder_release = ReleaseInfo::default();
    let folder_sps = segments
        .iter()
        .any(|s| normalize_folder_name(s) == "sps" || normalize_folder_name(s) == "sp");
    let folder_says_episode_count = {
        static RE_COUNT: OnceLock<Regex> = OnceLock::new();
        let re = re_cell(
            &RE_COUNT,
            r"(?:全|共)\s*\d{1,4}\s*[集话話期]|\d{1,4}\s*[-~至到]\s*\d{1,4}\s*[集话話期]",
        );
        segments
            .iter()
            .any(|seg| seg.contains("更新至") || seg.contains("更新到") || re.is_match(seg))
    };
    let seg_count = segments.len();
    let special_subfolder_label = segments
        .last()
        .and_then(|seg| super::folder_roles::special_subfolder_label(seg));
    let mut work_segments: Vec<(usize, String, super::titles::FolderSegmentInfo)> = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        if seg.bytes().any(|b| b.is_ascii_alphabetic()) {
            let seg_release = detect_release(seg);
            if seg_release.resolution.is_some() {
                folder_release.resolution = seg_release.resolution.clone();
            }
            if !seg_release.hdr.is_empty() {
                folder_release.hdr = seg_release.hdr.clone();
            }
            if seg_release.source.is_some() {
                folder_release.source = seg_release.source.clone();
            }
            if seg_release.video_codec.is_some() {
                folder_release.video_codec = seg_release.video_codec.clone();
            }
        }
        let seg_ids = strip_ids_and_edition(seg).ids;
        if folder_ids.tmdb.is_none() && seg_ids.tmdb.is_some() {
            folder_ids.tmdb = seg_ids.tmdb;
        }
        if folder_ids.imdb.is_none() && seg_ids.imdb.is_some() {
            folder_ids.imdb = seg_ids.imdb;
        }
        if folder_ids.tvdb.is_none() && seg_ids.tvdb.is_some() {
            folder_ids.tvdb = seg_ids.tvdb;
        }
        let seg_for_parse = if path_is_movie {
            (*seg).to_owned()
        } else {
            convert_bu_season(seg)
        };
        let mut info = parse_folder_segment(&seg_for_parse);
        let bare_numeric_season = seg.trim().chars().all(|c| c.is_ascii_digit())
            || seg
                .trim()
                .chars()
                .all(|c| "壹贰貳叁參参肆伍陆陸柒捌玖拾佰".contains(c));
        if bare_numeric_season
            && !seg.trim().is_empty()
            && super::tokens::parse_number_token(seg.trim()).is_some()
        {
            let value = super::tokens::parse_number_token(seg.trim()).unwrap_or(0);
            if (1..=99).contains(&value) {
                let parent_has_title = i > 0 && {
                    let prev_raw = segments[i - 1];
                    let prev_seg = if path_is_movie {
                        prev_raw.to_owned()
                    } else {
                        convert_bu_season(prev_raw)
                    };
                    !parse_folder_segment(&prev_seg).titles.is_empty()
                };
                if parent_has_title {
                    info.season = Some(FolderSeason::Regular(value));
                    info.titles.clear();
                    info.loose_titles.clear();
                    info.year = None;
                } else {
                    info.season = None;
                }
            }
        }
        if special_subfolder_label.is_some() && i + 1 == seg_count {
            info.titles.clear();
            info.loose_titles.clear();
            info.year = None;
        }
        let depth = seg_count - i;
        if info.miniseries {
            folder_miniseries = true;
        }
        if info.final_season {
            folder_final_season = true;
        }
        if let Some(y) = trailing_wrapped_year(seg) {
            folder_wrapped_year = Some(y);
            folder_year = Some(y);
        }
        for lt in &info.loose_titles {
            let key = lowercase_key(lt);
            if folder_loose_titles
                .iter()
                .all(|(_, x)| lowercase_key(x) != key)
            {
                folder_loose_titles.push((depth, lt.clone()));
            }
        }
        if let Some(season) = info.season {
            folder_season = Some(season);
        }
        if folder_edition.is_none() && info.edition.is_some() {
            folder_edition = info.edition.clone();
        }
        if info.titles.is_empty() {
            if info.year.is_some()
                && (seg.contains('(')
                    || seg.contains('[')
                    || seg.contains('（')
                    || seg.contains('【')
                    || seg.contains('年'))
            {
                folder_year = info.year;
            }
            continue;
        }
        // A work-level folder: remember it for metadata and title candidates.
        let mut ambiguous_year_title = false;
        if let Some(year) = info.year {
            folder_year = Some(year);
            let wrapped = seg.contains('(')
                || seg.contains('[')
                || seg.contains('（')
                || seg.contains('【')
                || seg.contains('年');
            let release_pack = {
                static RE_PACK: OnceLock<Regex> = OnceLock::new();
                let re = re_cell(
                    &RE_PACK,
                    r"(?i)(?:^|[\s._-])(?:S\d{1,2}|Season[ ._-]?\d{1,2}|Series[ ._-]?\d{1,2}|COMPLETE|WEB-?DL|WEBRip|Blu-?Ray|BDRip|HDTV|REMUX|\d{3,4}[pi]|x26[45]|H\.?26[45]|HEVC|AAC|DDP\d?)(?:$|[\s._-])",
                );
                re.is_match(seg)
            };
            // A year after a two-language name is a tag of the work.
            if !is_bilingual(&info.titles)
                && series_folder_year_is_title(
                    year,
                    file_names,
                    path_is_series,
                    path_is_movie,
                    path_is_variety,
                    wrapped,
                    release_pack,
                )
            {
                if let Some(base) = info.titles.first().cloned() {
                    let full = format!("{} {}", base, year);
                    let mut new_titles = vec![full];
                    for t in info.titles {
                        if new_titles
                            .iter()
                            .all(|x| title_fold_key(x) != title_fold_key(&t))
                        {
                            new_titles.push(t);
                        }
                    }
                    info.titles = new_titles;
                    ambiguous_year_title = true;
                }
            }
            if !wrapped && !ambiguous_year_title {
                for t in &info.titles {
                    folder_year_titles.push((t.clone(), year));
                }
            }
        }
        work_segments.push((seg_count - i, (*seg).to_owned(), info));
    }

    // Nearest work folder first, but keep older work levels as alternate
    // titles for bilingual folder layouts such as `中文名/English/日本語`.
    let mut folder_base_title: Option<(String, u32)> = None;
    work_segments.reverse();
    if work_segments.len() >= 2 {
        let nearest = work_segments[0].2.titles.clone();
        let parent = work_segments[1].2.titles.clone();
        if let (Some(child_title), Some(parent_title)) = (nearest.first(), parent.first()) {
            static TRAILING_NUM: OnceLock<Regex> = OnceLock::new();
            let re = re_cell(&TRAILING_NUM, r"^(.*?)[ ._-]*(\d{1,2})$");
            if let Some(cap) = re.captures(child_title) {
                let base = cap.get(1).map(|m| m.as_str().trim()).unwrap_or("");
                if !base.is_empty() && lowercase_key(base) == lowercase_key(parent_title) {
                    if let Ok(n) = cap.get(2).unwrap().as_str().parse::<u32>() {
                        if (2..=50).contains(&n) {
                            folder_season = Some(FolderSeason::Regular(n));
                            folder_base_title = Some((parent_title.clone(), n));
                            if let Some(first) = work_segments[0].2.titles.first_mut() {
                                *first = parent_title.clone();
                            }
                            for extra in work_segments[0].2.titles.iter_mut().skip(1) {
                                if let Some(base) =
                                    extra.strip_suffix(cap.get(2).map(|m| m.as_str()).unwrap_or(""))
                                {
                                    *extra = base.trim_end_matches([' ', '-', '.']).to_owned();
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for (depth, _seg, info) in &work_segments {
        for t in &info.titles {
            let key = lowercase_key(t);
            if folder_work_titles.iter().all(|f| lowercase_key(f) != key) {
                folder_work_titles.push(t.clone());
            }
            let script = super::tokens::classify_script(t);
            if folder_titles.iter().all(|f| lowercase_key(&f.text) != key) {
                folder_titles.push(ParsedTitle {
                    text: t.clone(),
                    script,
                    origin: TitleOrigin::Folder(*depth),
                });
            }
        }
    }

    // Parts: upper/middle/lower and CD/Part markers are extracted for every
    // file, independent of whether a matching sibling exists.
    let (folder_season_digits, folder_has_middle, mut parts) =
        prepare_part_state(file_names, folder_season);

    let (collection_candidates, collection_group_strip, serial_strip, direct_cjk_allow) =
        prepare_file_groups(file_names, path_is_movie);
    let paren_episode = paren_episode_groups(file_names);
    let folder_in_personal_capture = segments.iter().any(|seg| {
        let lower = seg.to_ascii_lowercase();
        lower.contains("相册")
            || lower.contains("相机")
            || lower.contains("手机")
            || lower.contains("dcim")
            || lower.contains("备份")
            || lower.contains("导入")
            || lower.contains("camera")
            || lower.contains("backup")
            || lower.contains("album")
    });

    let folder_title_keys = build_folder_title_keys(&folder_titles, &folder_year_titles);
    let folder_prefix_index = super::folder_prefix::folder_prefix_index(&folder_titles);
    let season_episode_group = super::folder_numbers::have_season_episode_shape(file_names);
    let fallback_prefix_keys = if folder_titles.is_empty() && folder_loose_titles.is_empty() {
        super::folder_prefix::fallback_prefix_keys(file_names)
    } else {
        Default::default()
    };
    let date_context = compute_date_context(&segments, folder_year, file_names);

    let mut weak_sibling_cache = WeakSiblingCache::new();

    let middle_part_keys: HashSet<String> = if folder_has_middle {
        static RE_COPY_SUFFIX: OnceLock<Regex> = OnceLock::new();
        let copy_re = re_cell(&RE_COPY_SUFFIX, r"(?:\s+\(\s*\d{1,3}\s*\))+\s*$");
        file_names
            .iter()
            .filter_map(|other| {
                let raw = file_stem(other);
                let no_emoji = strip_emoji(raw);
                let norm = normalize_fullwidth(&no_emoji).into_owned();
                let cleaned = copy_re.replace(&norm, "").into_owned();
                let (_, true, _, s2, e2) = find_part_marker(&cleaned)? else {
                    return None;
                };
                let mut ob = String::new();
                ob.push_str(&cleaned[..s2]);
                ob.push(' ');
                ob.push_str(&cleaned[e2..]);
                Some(title_fold_key(ob.trim()))
            })
            .collect()
    } else {
        HashSet::new()
    };

    let mut analyses: Vec<Analysis> = Vec::with_capacity(file_names.len());
    for (i, file) in file_names.iter().enumerate() {
        let raw_stem = file_stem(file);
        let mut removals: Vec<(usize, usize)> = Vec::new();
        if collection_group_strip[i] {
            if let Some((_, start, end)) = collection_candidates[i] {
                removals.push((start, end));
            }
        }
        removals.sort_unstable();
        let stem_owned = if removals.is_empty() {
            None
        } else {
            let mut out = String::with_capacity(raw_stem.len());
            let mut cursor = 0;
            for (start, end) in removals {
                if start < cursor {
                    continue;
                }
                out.push_str(&raw_stem[cursor..start]);
                out.push(' ');
                cursor = end;
            }
            out.push_str(&raw_stem[cursor..]);
            Some(out)
        };
        let stem_pre_norm: &str = stem_owned.as_deref().unwrap_or(raw_stem);
        let stem_no_emoji: Cow<'_, str> = if stem_pre_norm.chars().any(is_emoji) {
            Cow::Owned(strip_emoji(stem_pre_norm))
        } else {
            Cow::Borrowed(stem_pre_norm)
        };
        let normalized_fw = normalize_fullwidth(stem_no_emoji.as_ref());
        let forced_paren_episode = paren_episode[i];
        let paren_base = forced_paren_episode
            .and_then(|episode| strip_paren_episode_base(normalized_fw.as_ref(), episode));
        let normalized_base: Cow<'_, str> = match &paren_base {
            Some(base) => Cow::Owned(base.clone()),
            None => Cow::Borrowed(normalized_fw.as_ref()),
        };
        let normalized_copy: Cow<'_, str> = if forced_paren_episode.is_some() {
            Cow::Borrowed(normalized_base.as_ref())
        } else {
            strip_copy_markers(normalized_base.as_ref())
        };
        let normalized_stem: Cow<'_, str> = if forced_paren_episode.is_some() {
            Cow::Borrowed(normalized_copy.as_ref())
        } else {
            clean_trailing_suffixes(normalized_copy.as_ref())
        };
        let mut base_owned: Option<String> = None;
        if serial_strip[i] {
            if let Some((_, end)) = leading_serial_parts(normalized_stem.as_ref()) {
                if end <= normalized_stem.len() {
                    base_owned = Some(normalized_stem[end..].to_owned());
                }
            }
        }
        // Copy suffixes such as ` (1)` are never part of a title.
        static RE_COPY_SUFFIX: OnceLock<Regex> = OnceLock::new();
        let copy_re = re_cell(&RE_COPY_SUFFIX, r"(?:\s+\(\s*\d{1,3}\s*\))+\s*$");
        let mut stem_buf: Option<String> = None;
        if forced_paren_episode.is_some() {
            static RE_PAREN_SUFFIX: OnceLock<Regex> = OnceLock::new();
            let paren_re = re_cell(&RE_PAREN_SUFFIX, r"\s*[\(（]\s*\d{1,4}\s*[\)）]\s*$");
            let base_stem: &str = base_owned.as_deref().unwrap_or(normalized_stem.as_ref());
            let replaced = paren_re.replace(base_stem, "");
            stem_buf = Some(replaced.into_owned());
        } else {
            let base_stem: &str = base_owned.as_deref().unwrap_or(normalized_stem.as_ref());
            if base_stem.contains('(') || base_stem.contains('（') {
                let replaced = copy_re.replace(base_stem, "");
                if replaced != base_stem {
                    stem_buf = Some(replaced.into_owned());
                }
            }
        }
        if stem_buf.is_none() {
            stem_buf = base_owned;
        }
        let mut stem_src: &str = stem_buf.as_deref().unwrap_or(normalized_stem.as_ref());
        let mut part_episode_candidate: Option<u32> = None;
        if let Some((value, _is_mid, is_down, start, end)) = find_part_marker(stem_src) {
            let mut part_value = value;
            if is_down {
                let mut base_buf = String::new();
                base_buf.push_str(&stem_src[..start]);
                base_buf.push(' ');
                base_buf.push_str(&stem_src[end..]);
                let base_key = title_fold_key(base_buf.trim());
                let has_middle = folder_has_middle && middle_part_keys.contains(&base_key);
                part_value = if has_middle { 3 } else { 2 };
            }
            let marker_slice = &stem_src[start..end];
            let part_word =
                contains_ascii_ci(marker_slice, "part") || contains_ascii_ci(marker_slice, "pt");
            if part_word
                && !path_is_movie
                && (path_is_series || folder_miniseries || folder_season.is_some())
            {
                part_episode_candidate = Some(part_value);
            }
            parts[i] = Some(part_value);
            let mut rebuilt = String::with_capacity(stem_src.len());
            rebuilt.push_str(&stem_src[..start]);
            rebuilt.push(' ');
            rebuilt.push_str(&stem_src[end..]);
            stem_buf = Some(rebuilt);
            stem_src = stem_buf.as_deref().unwrap();
        }
        let stem: &str = stem_src.trim();
        let bracket_match = leading_bracket_title_match(stem, &folder_title_keys);
        let bracket_stem_owned = bracket_match.as_ref().map(|(stem, _)| stem.clone());
        let bracket_prefix_end = bracket_match.as_ref().map(|(_, end)| *end);
        let stem: &str = bracket_stem_owned.as_deref().unwrap_or(stem);
        let single_collection_candidate =
            !collection_group_strip[i] && collection_candidates[i].is_some();

        let pure_date_info = super::folder_numbers::pure_date_file(stem);
        let pure_date_usable =
            pure_date_info.is_some() && !folder_titles.is_empty() && !folder_in_personal_capture;
        let pure_date_marker = pure_date_info
            .as_ref()
            .and_then(|(_, marker)| marker.clone());
        if (is_camcorder_or_garbage(stem) && !pure_date_usable)
            || (pure_date_info.is_some() && !pure_date_usable)
        {
            let display = fallback_display_name(stem);
            analyses.push(Analysis {
                media: ParsedMedia {
                    kind: ParsedKind::Unknown,
                    titles: Vec::new(),
                    year: None,
                    air_date: None,
                    final_season: false,
                    numbering: Numbering::None,
                    episode_title: None,
                    part: None,
                    edition: None,
                    ids: Default::default(),
                    release: ReleaseInfo::default(),
                    confidence: Confidence::Low,
                    display_name: display,
                },
                stem: stem.to_owned(),
                camcorder: true,
                extra: None,
                own_titles: Vec::new(),
                loose_titles: Vec::new(),
                own_year: None,
                hit: None,
                group_inferred: false,
                provisional_kind: ProvisionalKind::Unknown,
                has_release_info: false,
                force_low_confidence: false,
                cap_medium_confidence: false,
                preserve_file_case: false,
            });
            continue;
        }

        let stripped = strip_ids_and_edition(stem);
        let mut ids = stripped.ids.clone();
        if ids.tmdb.is_none() {
            ids.tmdb = folder_ids.tmdb;
        }
        if ids.imdb.is_none() {
            ids.imdb = folder_ids.imdb.clone();
        }
        if ids.tvdb.is_none() {
            ids.tvdb = folder_ids.tvdb;
        }
        let (whole_collection, work_without_collection) =
            extract_whole_season_collection(&stripped.work);
        let annotated = strip_annotations(&work_without_collection);
        let mut release = detect_release(&annotated);
        if release.resolution.is_none() {
            release.resolution = folder_release.resolution.clone();
        }
        if release.hdr.is_empty() {
            release.hdr = folder_release.hdr.clone();
        }
        if release.source.is_none() {
            release.source = folder_release.source.clone();
        }
        if release.video_codec.is_none() {
            release.video_codec = folder_release.video_codec.clone();
        }
        let (work_after_groups, leading_group) = strip_leading_groups(&annotated);
        if let Some(g) = leading_group {
            release.release_group = Some(g);
        }
        let (file_final_season, work_no_final) = strip_final_season_marker(&work_after_groups);
        let work_no_bu = if path_is_movie {
            work_no_final
        } else {
            convert_bu_season(&work_no_final)
        };
        let work_converted = convert_ordinal_season(&work_no_bu);
        let work_stereo = strip_stereo_tags(&work_converted);
        let work_stripped_tail = strip_trailing_language_completion(work_stereo.as_ref());
        let work_base: &str = work_stripped_tail.as_ref();
        let (leading_date, work_after_date) = super::folder_numbers::split_leading_date(work_base);
        let work: &str = work_after_date.as_deref().unwrap_or(work_base);
        let protected_prefix =
            resolve_protected_prefix(work, &folder_prefix_index, &fallback_prefix_keys);
        let masked_work_owned = protected_prefix
            .as_ref()
            .map(|(end, _)| super::folder_prefix::mask_prefix(work, *end));
        let work_num: &str = masked_work_owned.as_deref().unwrap_or(work);
        let edition_tag = stripped.edition_tag;

        let mut hit = detect_numbering_ctx(work_num, direct_cjk_allow);
        hit = super::folder_numbers::apply_season_episode_override(
            hit,
            work_num,
            season_episode_group,
        );
        hit = apply_forced_numbering(hit, forced_paren_episode, stem, work_num, folder_season);
        let full_date_hit = detect_full_date(work_num);
        let mut date_title: Option<String> = None;
        let mut force_low = false;
        let month_day = detect_month_day(work_num);
        let month_day_applicable = month_day.is_some()
            && full_date_hit.is_none()
            && hit.as_ref().is_none_or(|h| h.strength == HitStrength::Weak);
        if month_day_applicable {
            if let Some((month, day, mstart, mend)) = month_day {
                let year_src = folder_year
                    .or(path_year_dir)
                    .or_else(|| first_year_in(work_num));
                if let Some(y) = year_src {
                    let season = match folder_season {
                        Some(FolderSeason::Regular(s)) => Some(s),
                        Some(FolderSeason::Special) => Some(0),
                        None => None,
                    };
                    let part = parts[i];
                    let issue = detect_issue(work);
                    hit = Some(NumberingHit {
                        numbering: Numbering::Date {
                            season,
                            year: y,
                            month,
                            day,
                            part,
                            issue,
                        },
                        start: mstart,
                        end: mend,
                        strength: HitStrength::Strong,
                        extra_part: part,
                    });
                } else {
                    date_title = Some(work[mstart..mend].to_owned());
                    force_low = true;
                    hit = Some(month_day_hit(
                        folder_season,
                        (month, day, mstart, mend),
                        parts[i],
                        detect_issue(work),
                    ));
                }
            }
        }
        if hit.is_none() && date_context {
            if let Some(short) = detect_short_date(work_num) {
                let mut numbering = Numbering::Date {
                    season: None,
                    year: short.year,
                    month: short.month,
                    day: short.day,
                    part: None,
                    issue: detect_issue(work),
                };
                numbering = apply_folder_season(numbering, folder_season);
                hit = Some(NumberingHit {
                    numbering,
                    start: short.start,
                    end: short.end,
                    strength: HitStrength::Weak,
                    extra_part: None,
                });
            }
        }
        hit = super::folder_numbers::apply_ep_prefix_short_date(
            hit.take(),
            work_num,
            parts[i],
            folder_season,
        );
        if let Some(ld) = leading_date {
            hit = Some(super::folder_numbers::apply_leading_date(
                hit.take(),
                ld,
                work_num,
                parts[i],
                folder_season,
            ));
        }
        if let Some((pure_date, _)) = &pure_date_info {
            hit = Some(NumberingHit {
                numbering: Numbering::Date {
                    season: None,
                    year: pure_date.year,
                    month: pure_date.month,
                    day: pure_date.day,
                    part: parts[i],
                    issue: detect_issue(work),
                },
                start: work_num.len(),
                end: work_num.len(),
                strength: HitStrength::Strong,
                extra_part: parts[i],
            });
        }
        if hit.is_none() {
            hit = detect_weak_sibling_hit(
                stem,
                work,
                i,
                date_context,
                path_year_dir,
                folder_season,
                &folder_titles,
                &folder_title_keys,
                path_is_movie,
                path_is_series,
                folder_says_episode_count,
                &mut weak_sibling_cache,
                file_names,
            );
        }
        if let Some(marker) = detect_mmdd_marker(work_num) {
            let (month, day, mstart, mend) = marker;
            let number = u32::from(month) * 100 + u32::from(day);
            let replaceable = hit.as_ref().is_none_or(|h| {
                matches!(&h.numbering, Numbering::Running { episodes } if episodes == &[number])
            });
            if replaceable {
                let year_src = folder_year.or(path_year_dir);
                let part = parts[i];
                hit = Some(match year_src {
                    Some(year) => NumberingHit {
                        numbering: apply_folder_season(
                            Numbering::Date {
                                season: None,
                                year,
                                month,
                                day,
                                part,
                                issue: detect_issue(work),
                            },
                            folder_season,
                        ),
                        start: mstart,
                        end: mend,
                        strength: HitStrength::Strong,
                        extra_part: part,
                    },
                    None => month_day_hit(folder_season, marker, part, detect_issue(work)),
                });
            }
        }
        let extra_work = trim_trailing_noise_for_extra(work);
        let filename_extra = detect_filename_extra(extra_work, hit.as_ref());
        let mut extra = folder_extra;
        if extra.is_some() && folder_sps && filename_extra.is_none() {
            if let Some(h) = &hit {
                if let Numbering::Special {
                    number: Some(_),
                    label,
                } = &h.numbering
                {
                    if !label.contains('.') {
                        extra = None;
                    }
                }
            }
        }
        if filename_extra.is_some() {
            extra = filename_extra.map(|(k, _)| k);
        }

        let release_start =
            if parts[i].is_some() || part_episode_candidate.is_some() || whole_collection.is_some()
            {
                let probe = format!("S01E01 {work_num}");
                find_release_start(&probe).map(|p| p.saturating_sub("S01E01 ".len()))
            } else {
                find_release_start(work_num)
            };
        let season_cue = super::numbering::detect_season_only(work_num);
        let mut title_cut = release_start.unwrap_or(work.len());
        let mut loose_cut = work.len();
        if let Some(h) = &hit {
            title_cut = title_cut.min(h.start);
            loose_cut = loose_cut.min(h.start);
        }
        if let Some((_, marker_start)) = filename_extra {
            title_cut = title_cut.min(marker_start);
            loose_cut = loose_cut.min(marker_start);
        }
        if let Some((_, season_start, _)) = season_cue {
            title_cut = title_cut.min(season_start);
            loose_cut = loose_cut.min(season_start);
        }
        if let Some(period_start) = period_title_cue_start(work_num) {
            if hit.as_ref().is_none_or(|h| period_start <= h.start) {
                title_cut = title_cut.min(period_start);
                loose_cut = loose_cut.min(period_start);
            }
        }
        let bracket_unnumbered =
            bracket_stem_owned.is_some() && hit.is_none() && bracket_prefix_end.is_some();
        if bracket_unnumbered {
            let end = bracket_prefix_end.unwrap_or(0).min(work.len());
            title_cut = title_cut.min(end);
            loose_cut = loose_cut.min(end);
        }
        let loose_titles = loose_title_candidates(&work[..loose_cut.min(work.len())]);
        let raw_title_region = &work[..title_cut.min(work.len())];
        let cleaned_title_region = super::titles::strip_year_release_languages(raw_title_region);
        let title_region = cleaned_title_region.as_str();
        let normal_extracted = extract_titles_from_region(title_region);
        let has_other_year = folder_wrapped_year.is_some_and(|fy| {
            static RE_4D: OnceLock<Regex> = OnceLock::new();
            let re = re_cell(&RE_4D, r"(?:19|20)\d{2}");
            let mut has_folder_year = false;
            let mut has_other = false;
            for m in re.find_iter(title_region) {
                if let Ok(y) = m.as_str().parse::<u16>() {
                    if y == fy {
                        has_folder_year = true;
                    } else {
                        has_other = true;
                    }
                }
            }
            !has_folder_year && has_other
        });
        let simple_protected = protected_prefix
            .as_ref()
            .is_some_and(|(pend, folder_match)| {
                folder_match.as_ref().is_some_and(|t| {
                    !super::folder_prefix::title_needs_protection(t)
                        && title_region
                            .get(*pend..)
                            .is_some_and(|rest| rest.trim().is_empty())
                })
            });
        let extracted = if simple_protected {
            normal_extracted
        } else if let Some((pend, folder_match)) = &protected_prefix {
            super::protected_titles::extract_protected_titles(
                title_region,
                *pend,
                folder_match.as_deref(),
                folder_year.or(folder_wrapped_year),
            )
        } else if folder_wrapped_year.is_some() && has_other_year {
            let edition = detect_edition_title(title_region);
            super::titles::ExtractedTitles {
                titles: split_title_candidates(title_region),
                year: None,
                edition,
            }
        } else {
            normal_extracted
        };
        let mut own_titles = extracted.titles.clone();
        let (roman_alt, roman_season) = super::roman_seasons::apply_roman_season(
            &mut own_titles,
            hit.as_ref(),
            work_num,
            path_is_movie,
        );
        let cap_medium_confidence = roman_season.is_some();
        if own_titles.len() == 1 && is_generic_filename_title(&own_titles[0]) {
            own_titles.clear();
        }
        append_collection_alt_titles(
            &mut own_titles,
            title_region,
            single_collection_candidate,
            hit.as_ref(),
        );
        rewrite_folder_derived_titles(
            &mut own_titles,
            folder_base_title.as_ref(),
            folder_season_digits.as_ref(),
            &folder_title_keys,
        );
        if let Some(alt) = roman_alt.as_ref() {
            insert_alt_title(&mut own_titles, alt);
        }
        // Folder and file both carry the same year inside the title
        // (`Winter of 1962`): keep it in the primary title and put the
        // stripped form second. A plain trailing year tag after a name
        // (`Doctor Marlowe 2005`) is a year, not part of the title.
        let year_in_title = apply_year_in_title(
            &mut own_titles,
            title_region,
            extracted.year,
            &folder_year_titles,
            &folder_titles,
        );
        let mut year = extracted.year;
        if year.is_none() && full_date_hit.is_none() && !(folder_year.is_some() && hit.is_some()) {
            static RE_TECH_RES: OnceLock<Regex> = OnceLock::new();
            let tech_re = re_cell(
                &RE_TECH_RES,
                r"(?i)\b\d{3,4}\s*[x×]\s*\d{3,4}\b|\b\d{3,4}[pi]\b",
            );
            let tail_for_year = &work[title_cut.min(work.len())..];
            let for_year = tech_re.replace_all(tail_for_year, " ");
            let y = super::titles::extract_year(&for_year);
            if y.year.is_some() && !y.remaining.trim().is_empty() {
                year = y.year;
            }
        }
        let own_title_year = year;
        year = year.or(folder_wrapped_year).or(folder_year);
        if year_in_title {
            year = None;
        }
        let forced_part_episode = if hit.is_none() {
            part_episode_candidate
        } else {
            None
        };
        if forced_part_episode.is_some() {
            parts[i] = None;
        }
        let mut numbering = hit
            .as_ref()
            .map(|h| h.numbering.clone())
            .unwrap_or(Numbering::None);
        if let Some(n) = whole_collection {
            let episodes: Vec<u32> = (1..=n).collect();
            numbering = if let Some((s, _, _)) = season_cue {
                Numbering::Season {
                    season: s,
                    episodes,
                    explicit_season: true,
                }
            } else {
                Numbering::Running { episodes }
            };
        } else if numbering == Numbering::None {
            if let Some(v) = forced_part_episode {
                numbering = Numbering::Running { episodes: vec![v] };
            }
        }
        if let Some(season) = roman_season {
            if let Numbering::Running { episodes } = numbering {
                numbering = Numbering::Season {
                    season,
                    episodes,
                    explicit_season: true,
                };
            }
        }
        let mut air_date = None;
        let stem_trimmed_for_movie = trim_trailing_noise_for_extra(stem).trim();
        let single_movie_number = kind != FolderKind::Show
            && (path_is_movie || folder_year.is_some())
            && file_names.len() == 1
            && !stem_trimmed_for_movie.is_empty()
            && stem_trimmed_for_movie.len() <= 4
            && stem_trimmed_for_movie.chars().all(|c| c.is_ascii_digit());
        if single_movie_number && extra.is_none() {
            numbering = Numbering::None;
        }
        if matches!(numbering, Numbering::Date { .. }) {
            if let Numbering::Date {
                year: dy,
                month,
                day,
                ..
            } = numbering
            {
                air_date = Some(super::AirDate {
                    year: dy,
                    month,
                    day,
                });
            }
        } else if let Some(d) = full_date_hit {
            air_date = Some(super::AirDate {
                year: d.year,
                month: d.month,
                day: d.day,
            });
        } else if let Some(d) = leading_date {
            if air_date.is_none() && !matches!(numbering, Numbering::Date { .. }) {
                air_date = Some(super::AirDate {
                    year: d.year,
                    month: d.month,
                    day: d.day,
                });
            }
        }
        // Specials directory: numbered entries become season 0 episodes.
        let bare_special_folder_file = special_subfolder_label
            .as_deref()
            .is_some_and(|label| label != "SP")
            && !work.trim().is_empty()
            && work.trim().chars().all(|c| c.is_ascii_digit());
        let mut converted_from_special_dir = super::folder_roles::convert_bare_special_folder(
            &mut numbering,
            special_subfolder_label.as_deref(),
            bare_special_folder_file,
        );
        if folder_sps && extra.is_some() {
            numbering = Numbering::None;
        }
        if !bare_special_folder_file
            && matches!(folder_season, Some(FolderSeason::Special))
            && extra.is_none()
        {
            match numbering.clone() {
                Numbering::Running { episodes } => {
                    numbering = Numbering::Season {
                        season: 0,
                        episodes,
                        explicit_season: true,
                    };
                    converted_from_special_dir = true;
                }
                Numbering::Special { number, ref label } => {
                    let marker_has_digit = hit.as_ref().is_some_and(|h| {
                        work.get(h.start..h.end)
                            .is_some_and(|m| m.chars().any(|c| c.is_ascii_digit()))
                    });
                    let keep_file_extra_label = special_subfolder_label.as_deref() == Some("番外")
                        && hit.as_ref().is_some_and(|h| h.start > 0);
                    if marker_has_digit && !label.contains('.') && !keep_file_extra_label {
                        if let Some(n) = number {
                            numbering = Numbering::Season {
                                season: 0,
                                episodes: vec![n],
                                explicit_season: true,
                            };
                            converted_from_special_dir = true;
                        }
                    }
                }
                _ => {}
            }
        }
        if !converted_from_special_dir
            && matches!(
                numbering,
                Numbering::Running { .. } | Numbering::Date { season: None, .. }
            )
        {
            numbering = apply_folder_season(numbering, folder_season);
        }
        if let Numbering::Date { issue, .. } = &mut numbering {
            if issue.is_none() {
                if let Some(detected) = detect_issue(work) {
                    *issue = Some(detected);
                }
            }
        }
        if numbering == Numbering::None
            && matches!(kind, FolderKind::Auto)
            && extra.is_none()
            && !single_movie_number
        {
            if let Some(super::numbering::FolderSeason::Regular(season)) = folder_season {
                numbering = Numbering::Season {
                    season,
                    episodes: Vec::new(),
                    explicit_season: true,
                };
            }
        }
        let mut episode_title = hit.as_ref().and_then(|h| {
            if matches!(h.numbering, Numbering::None) {
                return None;
            }
            let tail = work.get(h.end..).unwrap_or("");
            clean_episode_title(tail)
        });
        if episode_title.is_none() && extra.is_some() {
            episode_title = own_titles.first().cloned();
        }
        if episode_title.is_none() && bracket_unnumbered {
            if let Some(end) = bracket_prefix_end {
                if let Some(rest) = work.get(end..) {
                    episode_title = clean_episode_title(rest.trim());
                }
            }
        }
        if episode_title.is_none() {
            episode_title = date_title.clone().or_else(|| pure_date_marker.clone());
        }
        if let Some(t) = &mut episode_title {
            *t = title_case_if_all_lower(t);
        }
        let part = parts[i].or_else(|| hit.as_ref().and_then(|h| h.extra_part));
        let edition = edition_tag
            .clone()
            .or_else(|| extracted.edition.clone())
            .or_else(|| detect_edition_title(work))
            .or_else(|| folder_edition.clone());
        let has_release_info = has_release_info(&release);

        if matches!(numbering, Numbering::Special { .. })
            && year == folder_year
            && extracted.year.is_none()
        {
            year = None;
        }
        let titles: Vec<ParsedTitle> = Vec::new();

        if bracket_unnumbered {
            force_low = true;
        }
        let provisional_kind = if bracket_unnumbered {
            ProvisionalKind::Episode
        } else if single_movie_number {
            ProvisionalKind::Movie
        } else if hit.is_some() || numbering != Numbering::None {
            ProvisionalKind::Episode
        } else if own_titles.is_empty() && folder_titles.is_empty() {
            ProvisionalKind::Unknown
        } else {
            ProvisionalKind::Movie
        };
        let mut kind_final = if extra.is_some() {
            ParsedKind::Extra(extra.unwrap_or(ExtraKind::Other))
        } else {
            match provisional_kind {
                ProvisionalKind::Episode => ParsedKind::Episode,
                ProvisionalKind::Movie => ParsedKind::Movie,
                ProvisionalKind::Unknown => ParsedKind::Unknown,
            }
        };
        // FolderKind enforcement at the single-file stage; Show handling for
        // movie-like files happens after group analysis.
        if kind == FolderKind::Movie && matches!(kind_final, ParsedKind::Episode) {
            kind_final = ParsedKind::Movie;
            numbering = Numbering::None;
        }

        let display_name = own_titles
            .first()
            .cloned()
            .unwrap_or_else(|| fallback_display_name(stem));

        analyses.push(Analysis {
            media: ParsedMedia {
                kind: kind_final,
                titles,
                year,
                air_date,
                final_season: folder_final_season || file_final_season,
                numbering,
                episode_title,
                part,
                edition,
                ids,
                release,
                confidence: Confidence::Low,
                display_name,
            },
            stem: stem.to_owned(),
            camcorder: false,
            extra,
            own_titles,
            loose_titles,
            own_year: own_title_year,
            hit,
            group_inferred: false,
            provisional_kind,
            has_release_info,
            force_low_confidence: force_low,
            cap_medium_confidence,
            preserve_file_case: false,
        });
    }
    post_process(
        analyses,
        &PostContext {
            folder,
            segments: &segments,
            file_names,
            kind,
            path_is_series,
            path_is_movie,
            folder_season,
            folder_titles: &folder_titles,
            folder_loose_titles: &folder_loose_titles,
            folder_title_keys: &folder_title_keys,
        },
    )
}

fn month_day_hit(
    folder_season: Option<FolderSeason>,
    (month, day, start, end): (u8, u8, usize, usize),
    part: Option<u32>,
    issue: Option<u32>,
) -> NumberingHit {
    let season = match folder_season {
        Some(FolderSeason::Regular(season)) => Some(season),
        Some(FolderSeason::Special) => Some(0),
        None => None,
    };
    NumberingHit {
        numbering: Numbering::MonthDay {
            season,
            month,
            day,
            part,
            issue,
        },
        start,
        end,
        strength: HitStrength::Strong,
        extra_part: part,
    }
}
