use std::borrow::Cow;
use std::sync::OnceLock;

use regex::Regex;

use super::*;

fn stereo_token_qualifies(tail: &str) -> bool {
    let trimmed = tail.trim_start_matches([' ', '.', '_', '-', '\t']);
    if trimmed.is_empty() {
        return false;
    }
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();
    let year_re = re_cell(&RE_YEAR, r"^(?:19|20)\d{2}(?:$|[^0-9])");
    if year_re.is_match(trimmed) {
        return true;
    }
    if find_release_start_anywhere(trimmed) == Some(0) {
        return true;
    }
    static RE_STEREO: OnceLock<Regex> = OnceLock::new();
    let stereo_re = re_cell(
        &RE_STEREO,
        r"(?i)^(3D|HSBS|H-SBS|Half-SBS|SBS|HOU|Half-OU)(?:$|[^A-Za-z0-9])",
    );
    if let Some(cap) = stereo_re.captures(trimmed) {
        let full = cap.get(0).unwrap();
        let token = cap.get(1).unwrap();
        let after = &trimmed[token.end()..];
        let _ = full;
        return stereo_token_qualifies(after);
    }
    false
}

pub(crate) fn strip_stereo_tags(region: &str) -> Cow<'_, str> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)(?:^|[^A-Za-z0-9])(3D|HSBS|H-SBS|Half-SBS|SBS|HOU|Half-OU)",
    );
    if !region
        .as_bytes()
        .iter()
        .any(|b| matches!(b.to_ascii_lowercase(), b'3' | b's' | b'h'))
    {
        return Cow::Borrowed(region);
    }
    if !(contains_ascii_ci(region, "3d")
        || contains_ascii_ci(region, "sbs")
        || contains_ascii_ci(region, "hou")
        || contains_ascii_ci(region, "half"))
    {
        return Cow::Borrowed(region);
    }
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut search = 0usize;
    while search < region.len() {
        let Some(cap) = re.captures(&region[search..]) else {
            break;
        };
        let token = cap.get(1).unwrap();
        let abs_start = search + token.start();
        let abs_end = search + token.end();
        let after_ok = region[abs_end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if after_ok && stereo_token_qualifies(&region[abs_end..]) {
            ranges.push((abs_start, abs_end));
        }
        let next = abs_end.max(search + 1);
        if next <= search {
            break;
        }
        search = next;
    }
    if ranges.is_empty() {
        return Cow::Borrowed(region);
    }
    let mut out = String::with_capacity(region.len());
    let mut cursor = 0;
    for (start, end) in ranges {
        if start < cursor {
            continue;
        }
        out.push_str(&region[cursor..start]);
        out.push(' ');
        cursor = end;
    }
    out.push_str(&region[cursor..]);
    Cow::Owned(out)
}

pub(crate) fn strip_folder_annotations(text: &str) -> Cow<'_, str> {
    static RE_RATING: OnceLock<Regex> = OnceLock::new();
    static RE_COUNT: OnceLock<Regex> = OnceLock::new();
    static RE_RANGE: OnceLock<Regex> = OnceLock::new();
    let mut current = text.to_owned();
    let mut changed = false;
    let rating = re_cell(
        &RE_RATING,
        r"(?i)[\[\(（【]?\s*(?:\x{8C46}\x{74E3}|IMDb|IMDB|imdb)\s*(?:评分)?\s*[:：]?\s*\d+(?:\.\d+)?\s*分?\s*[\]\)）】]?",
    );
    let count = re_cell(
        &RE_COUNT,
        r"(?:(?:全|共)\s*\d{1,4}\s*[集话話期]|更新至?\s*\d{1,4}\s*[集话話期]|\d{1,4}\s*[-~–—至到]\s*\d{1,4}\s*[集话話期])",
    );
    let range = re_cell(
        &RE_RANGE,
        r"(?:^|[\s._\-\(（【])\d{1,2}\s*[-~–—]\s*\d{1,3}(?:$|[\s._\-\]）】\)])",
    );
    if current.contains('豆') || contains_ascii_ci(&current, "imdb") {
        let replaced = rating.replace_all(&current, " ");
        if replaced != current {
            current = replaced.into_owned();
            changed = true;
        }
    }
    if current.contains('集')
        || current.contains('话')
        || current.contains('話')
        || current.contains('期')
        || current.contains("更新")
    {
        let replaced = count.replace_all(&current, " ");
        if replaced != current {
            current = replaced.into_owned();
            changed = true;
        }
    }
    if current.contains('-')
        || current.contains('~')
        || current.contains('–')
        || current.contains('—')
        || current.contains('至')
        || current.contains('到')
    {
        let replaced = range.replace_all(&current, " ");
        if replaced != current {
            current = replaced.into_owned();
            changed = true;
        }
    }
    if changed {
        Cow::Owned(current)
    } else {
        Cow::Borrowed(text)
    }
}

fn is_year_release_language(word: &str) -> bool {
    const LANGS: [&str; 16] = [
        "KOREAN", "JAPANESE", "CHINESE", "FRENCH", "GERMAN", "ITALIAN", "SPANISH", "RUSSIAN",
        "HINDI", "THAI", "MULTI", "DUAL", "VOSTFR", "SUBBED", "DUBBED", "ENGLISH",
    ];
    let lower = word.to_ascii_lowercase();
    LANGS.iter().any(|l| l.to_ascii_lowercase() == lower)
}

fn is_release_continuation_token(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if lower.len() <= 1 || token.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if is_year_release_language(token) {
        return true;
    }
    matches!(
        lower.as_str(),
        "web"
            | "dl"
            | "web-dl"
            | "webrip"
            | "rip"
            | "blu"
            | "ray"
            | "bluray"
            | "blu-ray"
            | "bdrip"
            | "brrip"
            | "remux"
            | "hdtv"
            | "hdtvrip"
            | "dvdrip"
            | "dvd"
            | "hd"
            | "bd"
            | "fhd"
            | "uhd"
            | "4k"
            | "hdr"
            | "hdr10"
            | "hdr10+"
            | "hdr10plus"
            | "dv"
            | "dovi"
            | "hlg"
            | "x264"
            | "x265"
            | "h264"
            | "h265"
            | "h.264"
            | "h.265"
            | "hevc"
            | "avc"
            | "av1"
            | "aac"
            | "flac"
            | "ddp"
            | "dts"
            | "atmos"
            | "truehd"
            | "ac3"
            | "eac3"
            | "opus"
            | "mp3"
            | "10bit"
            | "bit"
            | "ma10p"
            | "hi10p"
            | "60fps"
            | "repack"
            | "proper"
            | "internal"
            | "limited"
            | "complete"
    )
}

pub(crate) fn strip_year_release_languages(text: &str) -> String {
    if !text.contains("19") && !text.contains("20") {
        return text.to_owned();
    }
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&TOKEN, r"[A-Za-z]+|[0-9]+");
    let tokens: Vec<&str> = re.find_iter(text).map(|m| m.as_str()).collect();
    let mut seen_year = false;
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (idx, m) in re.find_iter(text).enumerate() {
        let raw = m.as_str();
        if raw.chars().all(|c| c.is_ascii_digit()) {
            if raw.len() == 4 {
                if let Ok(year) = raw.parse::<u32>() {
                    if is_year_number(year) {
                        seen_year = true;
                    }
                }
            }
            continue;
        }
        if seen_year && is_year_release_language(raw) {
            let next_ok = tokens
                .get(idx + 1)
                .is_none_or(|next| is_release_continuation_token(next));
            if next_ok {
                ranges.push((m.start(), m.end()));
            }
        }
    }
    if ranges.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end) in ranges {
        if start < cursor {
            continue;
        }
        out.push_str(&text[cursor..start]);
        out.push(' ');
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

pub(crate) fn extract_titles_from_region(region: &str) -> ExtractedTitles {
    let language_stripped = strip_year_release_languages(region);
    let stereo = strip_stereo_tags(&language_stripped);
    let ye = extract_year(stereo.as_ref());
    let year = ye.year;
    let edition = detect_edition(stereo.as_ref());
    let titles = split_title_candidates(&ye.remaining);
    ExtractedTitles {
        titles,
        year,
        edition,
    }
}

pub(crate) fn clean_episode_title(tail: &str) -> Option<String> {
    let cut = find_release_start_anywhere(tail).unwrap_or(tail.len());
    let candidate = &tail[..cut];
    let candidate = strip_emoji(candidate);
    let replaced = candidate.replace(
        [
            '.', '_', '．', '·', '[', ']', '【', '】', '(', ')', '（', '）', '「', '」', '『',
            '』', '“', '”', '‘', '’', '"', '\'',
        ],
        " ",
    );
    let without_noise = title_noise_re().replace_all(&replaced, " ");
    let mut cleaned = normalize_spaces(&without_noise);
    cleaned = cleaned
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '-' | '–'
                        | '—'
                        | '_'
                        | '.'
                        | ','
                        | '，'
                        | '。'
                        | ':'
                        | '：'
                        | '['
                        | ']'
                        | '('
                        | ')'
                        | '/'
                        | '\\'
                )
        })
        .to_owned();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}
