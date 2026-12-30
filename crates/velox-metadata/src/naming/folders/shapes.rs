//! Naming shapes that only make sense when the folder is read as a whole.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use super::*;
use crate::naming::folder_numbers::detect_leading_date;
use crate::naming::numbering::detect_numbering;

/// True when the names include both a Chinese and a Latin-script title.
pub(super) fn is_bilingual(titles: &[String]) -> bool {
    use crate::naming::tokens::{classify_script, contains_han};
    titles.iter().any(|t| contains_han(t))
        && titles
            .iter()
            .any(|t| classify_script(t) == crate::naming::TitleScript::Latin)
}

/// Two-language names carry the year beside them: no looser variant may glue
/// it back onto either name.
pub(super) fn drop_year_from_bilingual(media: &mut ParsedMedia) {
    let Some(year) = media.year else {
        return;
    };
    let texts: Vec<String> = media.titles.iter().map(|t| t.text.clone()).collect();
    if is_bilingual(&texts) {
        let year = year.to_string();
        media
            .titles
            .retain(|t| t.origin != TitleOrigin::Loose || !t.text.contains(&year));
    }
}

/// Categories that hold both series and single films.
pub(super) fn is_mixed_category(seg: &str) -> bool {
    matches!(
        folder_category_lower(seg).as_str(),
        "纪录片" | "记录片" | "documentary" | "documentaries" | "动画"
    )
}

fn normalized_stem(file: &str) -> String {
    normalize_fullwidth(&strip_emoji(file_stem(file))).into_owned()
}

/// Cheap test before a shape that starts with a number is normalised and matched.
fn may_start_with_digit(file: &str) -> bool {
    file.chars()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| c.is_numeric() || !c.is_alphabetic() && !c.is_ascii())
        || file.trim_start().starts_with(|c: char| c.is_ascii_digit())
}

fn is_main(a: &Analysis) -> bool {
    !a.camcorder && a.extra.is_none()
}

/// Turn a file into an episode named after its folder.
fn make_folder_episode(
    a: &mut Analysis,
    number: u32,
    subtitle: String,
    season: Option<FolderSeason>,
) {
    a.media.kind = ParsedKind::Episode;
    a.media.numbering = apply_folder_season(
        Numbering::Running {
            episodes: vec![number],
        },
        season,
    );
    a.media.episode_title = Some(subtitle);
    a.media.part = None;
    a.media.year = None;
    a.own_year = None;
    a.hit = None;
    a.group_inferred = true;
}

/// How many videos carry the folder's content; subtitles and extras do not.
pub(super) fn main_video_count(analyses: &[Analysis], files: &[&str]) -> usize {
    analyses
        .iter()
        .zip(files)
        .filter(|(a, file)| a.extra.is_none() && !crate::naming::input::is_subtitle(file))
        .count()
}

/// The stem, without what copying, re-saving or a subtitle's language tag
/// added to the video's name.
fn code_stem(file: &str) -> String {
    static RE_TAG: OnceLock<Regex> = OnceLock::new();
    static RE_QUALITY: OnceLock<Regex> = OnceLock::new();
    let mut stem = strip_copy_markers(&normalized_stem(file)).into_owned();
    let quality = re_cell(
        &RE_QUALITY,
        r"(?i)[ _.-](?:高清|超清|中字|国语中字|简中|繁中|高码率|4k|1080p|2160p|720p|hd)$",
    );
    while let Some(at) = quality.find(&stem).map(|m| m.start()) {
        stem.truncate(at);
    }
    if crate::naming::input::is_subtitle(file) {
        let tag = re_cell(
            &RE_TAG,
            r"(?i)[._][a-z]{2,4}(?:-[a-z]{2,4})?(?:[._](?:forced|sdh|default))?$",
        );
        if let Some(m) = tag.find(&stem) {
            stem.truncate(m.start());
        }
    }
    stem
}

/// A file named with a short meaningless code takes what the folder says.
pub(super) fn apply_folder_code(analyses: &mut [Analysis], ctx: &PostContext<'_>) {
    if ctx.kind == FolderKind::Movie || main_video_count(analyses, ctx.file_names) != 1 {
        return;
    }
    let Some(folder) = ctx.segments.last() else {
        return;
    };
    static RE_CODE: OnceLock<Regex> = OnceLock::new();
    static RE_SE: OnceLock<Regex> = OnceLock::new();
    let code_re = re_cell(&RE_CODE, r"^[a-z0-9]{1,12}(?:[-_.][a-z0-9]{1,12}){0,3}$");
    let se_re = re_cell(
        &RE_SE,
        r"(?i)(?:^|[^A-Za-z0-9])S(\d{1,2})[ ._-]?E(\d{1,4})(?:$|[^A-Za-z0-9])",
    );
    let folder_number = se_re.captures(folder).and_then(|cap| {
        Some((
            cap.get(1)?.as_str().parse::<u32>().ok()?,
            cap.get(2)?.as_str().parse::<u32>().ok()?,
        ))
    });
    let folder_words: HashSet<String> = folder
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .map(str::to_ascii_lowercase)
        .collect();
    let has_title = !ctx.folder_titles.is_empty();
    for (i, a) in analyses.iter_mut().enumerate() {
        let stem = code_stem(ctx.file_names[i]);
        let stem = stem.as_str();
        if a.extra.is_some()
            || !has_title
            || stem.len() > 20
            || !code_re.is_match(stem)
            || first_year_in(stem).is_some()
            || stem
                .split(['-', '_', '.'])
                .any(|w| folder_words.contains(w))
            || detect_numbering(stem).is_some_and(|h| h.strength == HitStrength::Strong)
        {
            continue;
        }
        // Without an episode in the folder name, ask for a code that has both
        // a separator and a digit, and a folder that names a dated work.
        let dated_work =
            trailing_wrapped_year(folder).is_some() || has_release_info(&detect_release(folder));
        if folder_number.is_none()
            && !(stem.contains(['-', '_', '.'])
                && stem.bytes().any(|b| b.is_ascii_digit())
                && dated_work)
        {
            continue;
        }
        a.camcorder = false;
        a.own_titles.clear();
        a.loose_titles.clear();
        a.hit = None;
        a.media.episode_title = None;
        a.media.part = None;
        match folder_number {
            Some((season, episode)) => {
                a.media.kind = ParsedKind::Episode;
                a.media.numbering = Numbering::Season {
                    season,
                    episodes: vec![episode],
                    explicit_season: true,
                };
                a.group_inferred = true;
            }
            None => {
                a.media.kind = ParsedKind::Movie;
                a.media.numbering = Numbering::None;
                a.force_low_confidence = true;
            }
        }
    }
}

/// `20240304 特别加长` in a show folder: the text is a note on that day's
/// episode. A text repeated on several days is the show's name instead.
pub(super) fn apply_date_notes(analyses: &mut [Analysis], folder_titles: &[ParsedTitle]) {
    if folder_titles.is_empty() {
        return;
    }
    let notes: Vec<Option<(String, String)>> = analyses
        .iter()
        .map(|a| {
            if !is_main(a) || !matches!(a.media.numbering, Numbering::Date { .. }) {
                return None;
            }
            let stem = a.stem.trim();
            let date = detect_leading_date(stem)?;
            let rest = stem[date.end..].trim_start_matches([' ', '.', '_', '-']);
            if detect_numbering(rest).is_some() {
                return None;
            }
            let title = a.own_titles.first()?;
            let named_like_folder = folder_titles
                .iter()
                .any(|ft| crate::naming::title_checks::title_keys_contain(title, &ft.text));
            if named_like_folder {
                return None;
            }
            Some((title_fold_key(title), clean_episode_title(rest)?))
        })
        .collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (key, _) in notes.iter().flatten() {
        *counts.entry(key).or_default() += 1;
    }
    for (a, note) in analyses.iter_mut().zip(&notes) {
        if let Some((key, text)) = note {
            if counts[key.as_str()] == 1 {
                a.own_titles.clear();
                a.loose_titles.clear();
                a.media.episode_title = Some(text.clone());
            }
        }
    }
}

/// `1-启程`, `02.重逢`: a near-continuous run of numbers, each with its own
/// title, is a series named by the folder.
pub(super) fn apply_numbered_titles(analyses: &mut [Analysis], ctx: &PostContext<'_>) {
    if ctx.kind == FolderKind::Movie || ctx.path_is_movie || ctx.folder_titles.is_empty() {
        return;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"^\s*(\d{1,3})\s*[-–—.、_]\s*(\D.*)$");
    let mut found: Vec<(usize, u32, String)> = Vec::new();
    for (i, a) in analyses.iter().enumerate() {
        if !is_main(a) {
            continue;
        }
        if !may_start_with_digit(ctx.file_names[i]) {
            continue;
        }
        let stem = normalized_stem(ctx.file_names[i]);
        let Some(cap) = re.captures(&stem) else {
            continue;
        };
        let (Ok(number), rest) = (cap[1].parse::<u32>(), &cap[2]) else {
            continue;
        };
        // A year means a numbered list of films; a marker means the number
        // is not the episode.
        if first_year_in(rest).is_some() || detect_numbering(rest).is_some() {
            continue;
        }
        let Some(title) = clean_episode_title(rest) else {
            continue;
        };
        if crate::naming::titles::is_marker_only_text(&title) {
            continue;
        }
        found.push((i, number, title));
    }
    let count = found.len();
    let main = analyses.iter().filter(|a| is_main(a)).count();
    if count < 3 || count * 3 < main * 2 {
        return;
    }
    let numbers: HashSet<u32> = found.iter().map(|f| f.1).collect();
    let titles: HashSet<String> = found.iter().map(|f| title_fold_key(&f.2)).collect();
    let low = numbers.iter().min().copied().unwrap_or(0);
    let high = numbers.iter().max().copied().unwrap_or(0);
    let span = (high - low) as usize + 1;
    if numbers.len() != count || titles.len() != count || span > count + (count / 4).max(1) {
        return;
    }
    let series_context = ctx.path_is_series
        || ctx.folder_season.is_some()
        || ctx.segments.iter().any(|s| s.trim() == "正片");
    for (i, number, title) in found {
        let a = &mut analyses[i];
        make_folder_episode(a, number, title, ctx.folder_season);
        a.own_titles.clear();
        a.loose_titles.clear();
        a.force_low_confidence = !series_context;
    }
}

/// Three or more `Part N - subtitle` files with different subtitles are the
/// episodes of one work, not a film cut into pieces.
pub(super) fn apply_subtitled_parts(analyses: &mut [Analysis], ctx: &PostContext<'_>) {
    if ctx.kind == FolderKind::Movie || ctx.path_is_movie || analyses.len() < 3 {
        return;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)^(.*?)(?:^|[ ._-])(?:part|pt)[ ._]*(\d{1,2}|[ivx]{1,5})[ ._]*[-–—:：._][ ._]*(\S.*)$",
    );
    type Part = (usize, u32, String, Option<u16>);
    let mut groups: HashMap<String, (String, Vec<Part>)> = HashMap::new();
    for (i, a) in analyses.iter().enumerate() {
        if !is_main(a) {
            continue;
        }
        if !ctx.file_names[i].contains(['p', 'P', 'ｐ', 'Ｐ']) {
            continue;
        }
        let stem = normalized_stem(ctx.file_names[i]);
        let Some(cap) = re.captures(&stem) else {
            continue;
        };
        let number = cap[2].parse::<u32>().ok().or_else(|| roman_value(&cap[2]));
        let (Some(number), Some(subtitle)) = (number, clean_episode_title(&cap[3])) else {
            continue;
        };
        let prefix = cap[1].trim_end_matches([' ', '.', '_', '-', '–', '—']);
        groups
            .entry(title_fold_key(prefix))
            .or_insert_with(|| (prefix.to_owned(), Vec::new()))
            .1
            .push((i, number, subtitle, first_year_in(&stem)));
    }
    for (prefix, parts) in groups.into_values() {
        let count = parts.len();
        let numbers: HashSet<u32> = parts.iter().map(|p| p.1).collect();
        let subtitles: HashSet<String> = parts.iter().map(|p| title_fold_key(&p.2)).collect();
        let years: HashSet<u16> = parts.iter().filter_map(|p| p.3).collect();
        // Different years are a film series.
        if count < 3 || numbers.len() != count || subtitles.len() != count || years.len() > 1 {
            continue;
        }
        let titles = extract_titles_from_region(&prefix).titles;
        let series_context = ctx.path_is_series || ctx.folder_season.is_some();
        for (i, number, subtitle, _) in parts {
            let a = &mut analyses[i];
            make_folder_episode(a, number, subtitle, ctx.folder_season);
            a.own_titles = titles.clone();
            a.loose_titles.clear();
            a.force_low_confidence = !series_context;
        }
    }
}

fn roman_value(text: &str) -> Option<u32> {
    const ROMAN: [&str; 12] = [
        "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii",
    ];
    ROMAN
        .iter()
        .position(|r| r.eq_ignore_ascii_case(text))
        .map(|p| p as u32 + 1)
}

/// In a season folder, `404` means season 4 episode 4. Names that spell out
/// their own season and episode neither prove nor disprove this.
pub(super) fn split_compact_numbers(analyses: &mut [Analysis], season: u32) {
    let base = season.saturating_mul(100);
    let spelled_out = |a: &Analysis| {
        a.hit
            .as_ref()
            .is_some_and(|h| matches!(h.numbering, Numbering::Season { .. }))
    };
    // Short numbers beside compact ones only mean mixed naming when some
    // sibling shows that the folder was renamed by hand.
    let mixed_naming = analyses.iter().any(|a| is_main(a) && spelled_out(a));
    let mut targets = Vec::new();
    for (i, a) in analyses.iter().enumerate() {
        if !is_main(a) {
            continue;
        }
        let episodes = match &a.media.numbering {
            Numbering::Season {
                season: own,
                episodes,
                ..
            } => {
                if *own != season {
                    return;
                }
                episodes
            }
            Numbering::Running { episodes } => episodes,
            _ => continue,
        };
        if episodes.iter().all(|ep| *ep > base && *ep < base + 100) {
            targets.push(i);
        } else if !(mixed_naming && episodes.iter().all(|ep| *ep < 100)) {
            // A number that is neither compact nor already short: these may
            // be absolute numbers.
            return;
        }
    }
    for i in targets {
        if let Numbering::Season { episodes, .. } | Numbering::Running { episodes } =
            &mut analyses[i].media.numbering
        {
            for ep in episodes.iter_mut() {
                *ep -= base;
            }
        }
    }
}

/// Numbering that is read from a name carrying no title of its own, where it
/// is as likely to be something else.
pub(super) fn is_guessed_number(file: &str, sections: usize, segments: &[&str]) -> bool {
    is_chapter_section(file, sections, segments) || is_dumped_bare_number(file, segments)
}

fn section_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    re_cell(
        &RE,
        r"^\s*[1-9]\d?\s*[-–.]\s*[1-9]\d?(?:$|[ ._、-]*([^0-9 ._、-].*)$)",
    )
}

/// How many names in the folder have the `1-2` shape.
pub(super) fn section_count(files: &[&str]) -> usize {
    files
        .iter()
        .filter(|f| may_start_with_digit(f) && section_regex().is_match(&normalized_stem(f)))
        .count()
}

/// `1-2 量与画线`: chapter and section of a course.
fn is_chapter_section(file: &str, sections: usize, segments: &[&str]) -> bool {
    if !may_start_with_digit(file) {
        return false;
    }
    let stem = normalized_stem(file);
    let Some(cap) = section_regex().captures(&stem) else {
        return false;
    };
    if segments
        .iter()
        .any(|s| parse_folder_segment(s).season.is_some())
    {
        return false;
    }
    match cap.get(1) {
        Some(text) => clean_episode_title(text.as_str()).is_some(),
        None => sections >= 2,
    }
}

/// `1.mp4` directly in a download, transfer or unnamed directory.
fn is_dumped_bare_number(file: &str, segments: &[&str]) -> bool {
    if !may_start_with_digit(file) {
        return false;
    }
    let stem = normalized_stem(file);
    let stem = stem.trim();
    if stem.is_empty() || stem.len() > 4 || !stem.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Some(folder) = segments.last() else {
        return false;
    };
    static RE_BUCKET: OnceLock<Regex> = OnceLock::new();
    let bucket = re_cell(
        &RE_BUCKET,
        r"(?i)^(?:下载|转存|离线下载|离线|我的下载|我的转存|downloads?|incoming|资源|分享|文件|合集|视频|新建文件夹|未命名|temp|tmp|files?|share|new folder)?[ _\-()（）]*\d*$",
    );
    bucket.is_match(folder.trim())
}

/// A year written directly against Chinese text (`2019巡回演唱会`). The title
/// keeps it; the year is read as well.
pub(super) fn year_before_chinese(stem: &str) -> Option<u16> {
    static RE: OnceLock<Regex> = OnceLock::new();
    if !stem.contains("19") && !stem.contains("20") {
        return None;
    }
    let re = re_cell(&RE, r"(?:^|[ ._\-(\[（【])((?:19|20)\d{2})(\p{Han})");
    let cap = re.captures(stem)?;
    // Followed by a counter or a class, the number is not a year.
    if "年级届集期话話号元个款次部".contains(&cap[2]) {
        return None;
    }
    let year: u16 = cap[1].parse().ok()?;
    crate::naming::tokens::is_year_number(u32::from(year)).then_some(year)
}
