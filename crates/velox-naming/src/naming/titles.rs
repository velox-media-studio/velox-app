use std::borrow::Cow;
use std::sync::OnceLock;

use regex::Regex;

use super::numbering::{detect_numbering, strip_folder_season, FolderSeason};
use super::release::{find_release_start, find_release_start_anywhere};
use super::tokens::{
    classify_script, contains_ascii_ci, contains_han, is_cjk_ideograph, is_year_number,
    lowercase_key, normalize_fullwidth, normalize_spaces, re_cell, strip_copy_markers, strip_emoji,
    token_script_family, trim_title_punct, ScriptFamily,
};
use super::{ExternalIds, ParsedTitle, TitleOrigin};

mod extract;
mod folders;
mod groups;

pub(crate) use extract::*;
pub(crate) use folders::*;
pub(crate) use groups::strip_leading_groups;

pub(crate) struct StripResult {
    pub work: String,
    pub ids: ExternalIds,
    pub edition_tag: Option<String>,
}

pub(crate) fn strip_ids_and_edition(stem: &str) -> StripResult {
    static RE_TMDB: OnceLock<Regex> = OnceLock::new();
    static RE_TVDB: OnceLock<Regex> = OnceLock::new();
    static RE_IMDB: OnceLock<Regex> = OnceLock::new();
    static RE_IMDB_BARE: OnceLock<Regex> = OnceLock::new();
    static RE_EDITION_TAG: OnceLock<Regex> = OnceLock::new();
    static RE_URL: OnceLock<Regex> = OnceLock::new();

    let mut ids = ExternalIds::default();
    let has_bracket = stem.contains('[') || stem.contains('{');
    let maybe_id = stem
        .bytes()
        .any(|b| matches!(b, b't' | b'T' | b'w' | b'W' | b'h' | b'H'));
    let lower = if maybe_id
        && ((has_bracket
            && (contains_ascii_ci(stem, "tmdb")
                || contains_ascii_ci(stem, "tvdb")
                || contains_ascii_ci(stem, "imdb")
                || contains_ascii_ci(stem, "edition")))
            || contains_ascii_ci(stem, "tt")
            || contains_ascii_ci(stem, "www.")
            || contains_ascii_ci(stem, "http"))
    {
        stem.to_ascii_lowercase()
    } else {
        String::new()
    };
    let mut edition_tag: Option<String> = None;
    let mut work = stem.to_owned();

    if has_bracket && lower.contains("tmdb") {
        let re = re_cell(
            &RE_TMDB,
            r"(?i)[\[\{]\s*tmdb(?:id)?\s*[-=: ]\s*(\d+)\s*[\]\}]",
        );
        if let Some(cap) = re.captures(&work) {
            ids.tmdb = cap.get(1).and_then(|m| m.as_str().parse::<u64>().ok());
        }
        work = re.replace_all(&work, " ").into_owned();
    }
    if has_bracket && lower.contains("tvdb") {
        let re = re_cell(
            &RE_TVDB,
            r"(?i)[\[\{]\s*tvdb(?:id)?\s*[-=: ]\s*(\d+)\s*[\]\}]",
        );
        if let Some(cap) = re.captures(&work) {
            ids.tvdb = cap.get(1).and_then(|m| m.as_str().parse::<u64>().ok());
        }
        work = re.replace_all(&work, " ").into_owned();
    }
    if has_bracket && lower.contains("imdb") {
        let re = re_cell(
            &RE_IMDB,
            r"(?i)[\[\{]\s*imdb(?:id)?\s*[-=: ]\s*(tt\d{5,10}|\d{5,10})\s*[\]\}]",
        );
        if let Some(cap) = re.captures(&work) {
            if let Some(m) = cap.get(1) {
                let raw = m.as_str();
                ids.imdb = Some(if raw.to_ascii_lowercase().starts_with("tt") {
                    format!("tt{}", &raw[2..])
                } else {
                    format!("tt{raw}")
                });
            }
        }
        work = re.replace_all(&work, " ").into_owned();
    }
    if ids.imdb.is_none() && lower.contains("tt") {
        let re = re_cell(
            &RE_IMDB_BARE,
            r"(?i)(?:^|[^A-Za-z0-9])(tt\d{5,10})(?:$|[^A-Za-z0-9])",
        );
        if let Some(cap) = re.captures(&work) {
            if let Some(m) = cap.get(1) {
                ids.imdb = Some(m.as_str().to_ascii_lowercase());
            }
        }
        work = re.replace_all(&work, " ").into_owned();
    }
    if has_bracket && lower.contains("edition") {
        let re = re_cell(
            &RE_EDITION_TAG,
            r"(?i)[\[\{]\s*edition\s*[-=: ]\s*([^\]\}]+?)\s*[\]\}]",
        );
        edition_tag = re
            .captures(&work)
            .and_then(|cap| cap.get(1))
            .map(|m| normalize_spaces(m.as_str()))
            .filter(|s| !s.is_empty());
        work = re.replace_all(&work, " ").into_owned();
    }
    if lower.contains("www.") || lower.contains("http") {
        let re = re_cell(
            &RE_URL,
            r"(?i)(?:https?://|www\.)[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+(?:/[A-Za-z0-9._~:/?#\[\]@!$&'()*+,;=%-]*)?",
        );
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for m in re.find_iter(&work) {
            let mut start = m.start();
            let bytes = work.as_bytes();
            while start > 0 {
                let prev = work[..start].chars().next_back().unwrap();
                let is_delim = prev.is_whitespace()
                    || matches!(
                        prev,
                        '.' | '_'
                            | '-'
                            | '['
                            | ']'
                            | '('
                            | ')'
                            | '【'
                            | '】'
                            | '/'
                            | '\\'
                            | ':'
                            | '|'
                    );
                if is_delim {
                    break;
                }
                start -= prev.len_utf8();
            }
            let _ = bytes;
            ranges.push((start, m.end()));
        }
        if !ranges.is_empty() {
            let mut out = String::with_capacity(work.len());
            let mut cursor = 0;
            for (start, end) in ranges {
                if start < cursor {
                    continue;
                }
                out.push_str(&work[cursor..start]);
                out.push(' ');
                cursor = end;
            }
            out.push_str(&work[cursor..]);
            work = out;
        }
    }

    StripResult {
        work,
        ids,
        edition_tag,
    }
}

pub(crate) fn strip_annotations(text: &str) -> Cow<'_, str> {
    static RE_ANNOT: OnceLock<Regex> = OnceLock::new();
    if !text.chars().any(|c| matches!(c, '全' | '共' | '更' | '完')) {
        return Cow::Borrowed(text);
    }
    let re = re_cell(
        &RE_ANNOT,
        r"(?:全|共)\s*\d+\s*[集话期]|更新至?\s*\d+\s*集|(?:【|\[|（|\()\s*完结\s*(?:】|\]|）|\))",
    );
    re.replace_all(text, " ")
}

fn title_noise_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    re_cell(
        &RE,
        r"TC抢先版|超前点映|合集版|珍藏版|完整版|未删减版|导演剪辑版|加长版|(?:4K|4k|数码|数字)?修复版|(?:4K|4k|数码|数字)?修复(?:[\s._\-\[\]\(\)【】：:]+|$)|超清版|高清版|蓝光版|无水印版|收藏版|国语版|粤语版|双语版|抢先版|加更版|纯享版|更新版|正式版|(?:双音轨|三音轨|多音轨|(?:[国粤英日韩中法德西意俄泰港台美越印尼语語文]{1,6})(?:音轨|双语|三语|多语|双字|中字|字幕|配音))|简繁字幕|简繁内封|特效字幕|外挂字幕|简中|繁中|中字|国语|粤语|韩语|简繁|中英|双语|字幕|内嵌|嵌字|无水印|未删减|高码率|高清|超清|蓝光|先导片|完结",
    )
}
fn edition_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    re_cell(
        &RE,
        r"(?i)终极剪辑版?|导演剪辑版?|剪辑版|加长版|未删减版?|完整版|修复版|珍藏版|Extended(?:[ .]+(?:Cut|Edition))?|Director'?s?[ .]+Cut|Uncut|UNRATED|Theatrical(?:[ .]+Cut)?|Final[ .]+Cut|Remastered|IMAX|Special[ .]+Edition",
    )
}

pub(crate) fn is_tag_only_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let replaced = title_noise_re().replace_all(trimmed, " ");
    let replaced = edition_re().replace_all(&replaced, " ");
    let rest = replaced
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '.' | '_'
                        | '-'
                        | '－'
                        | '·'
                        | '['
                        | ']'
                        | '('
                        | ')'
                        | '【'
                        | '】'
                        | '（'
                        | '）'
                        | ':'
                        | '：'
                )
        })
        .trim();
    rest.is_empty()
}

pub(crate) fn is_marker_only_text(text: &str) -> bool {
    static RE_MARKERS: OnceLock<Regex> = OnceLock::new();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    const CUES: &str = "加先大完超修预番特花幕第全正高蓝收无国粤英日韩中双简繁片版集季期话話回纯会录精重新老电纪结终終最";
    let has_cue = trimmed
        .chars()
        .any(|c| c.is_ascii_alphabetic() || CUES.contains(c));
    if !has_cue {
        return false;
    }
    let noise = title_noise_re().replace_all(trimmed, " ");
    let edition = edition_re().replace_all(&noise, " ");
    let re = re_cell(
        &RE_MARKERS,
        r"(?i)(?:第\s*[0-9零〇一二两兩三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰]+\s*[季部集话話回期]|全\s*\d+\s*[集话話期]|S\d{1,2}(?:[ ._-]*(?:EP|E)[ ._-]?\d{1,4})?|(?:Season|Series|Staffel|Saison|Temporada|Stagione|Seizoen|Sezon|Сезон|시즌|Phan|Musim)(?:[ ._-]*[0-9]{1,2})?|\d{1,2}[ ._-]*(?:Season|Series|Staffel|Saison|Temporada|Stagione|Seizoen|Sezon|Сезон|시즌)|\d{1,4}\s*(?:화|회|Tap|Tập|Folge|Staffel|Season|Saison|Sezon)|(?:Episode|Ep\.?|Folge|Capítulo|Capitulo|Cap\.?|Episódio|Episodio|Puntata|Серия|Tập|Aftlevering|Aflevering|Odcinek|Bölüm|Bolum)(?:[ ._-]*\d{1,4})?|最终季|最終季|最终章|最終章|(?:The[ ._-]+)?Final[ ._-]+(?:Season|Chapters?)|OVA|OAD|SP\d*|大结局|完结|完|番外篇?|特别篇|特別篇|预告片?|先导片?|花絮|幕后|特典|总集篇|正片|加更版|纯享版|会员版|修复版?|超清版?|高清版?|蓝光版?|收藏版|完整版|无水印版?|\d{3,4}[pi]|4K|4k|UHD|HDR10\+?|HEVC|AVC|x26[45])",
    );
    let rest = re.replace_all(&edition, " ");
    rest.chars().all(|c| !c.is_alphanumeric())
}

pub(crate) fn has_edition_hint(text: &str) -> bool {
    text.contains('版')
        || text.contains("导演")
        || text.contains("加长")
        || text.contains("未删减")
        || text.contains("修复")
        || text.contains("重制")
        || contains_ascii_ci(text, "extended")
        || contains_ascii_ci(text, "cut")
        || contains_ascii_ci(text, "uncut")
        || contains_ascii_ci(text, "remastered")
        || contains_ascii_ci(text, "imax")
        || contains_ascii_ci(text, "edition")
        || contains_ascii_ci(text, "unrated")
}

pub(crate) fn detect_edition(text: &str) -> Option<String> {
    static RE_ED_DIR: OnceLock<Regex> = OnceLock::new();
    static RE_ED_EXT: OnceLock<Regex> = OnceLock::new();
    if !has_edition_hint(text) {
        return None;
    }
    let re_dir = re_cell(
        &RE_ED_DIR,
        r"终极剪辑版?|导演剪辑版?|剪辑版|加长版|未删减版?|完整版|修复版|重制版|新版|老版|珍藏版|(?i:UNRATED|UNCUT)",
    );
    let edition_ok = |m: regex::Match<'_>| -> bool {
        if m.start() == 0 {
            return false;
        }
        if m.as_str() == "UNRATED" {
            return true;
        }
        let raw_token = m.as_str();
        let chinese_edition = raw_token.contains('版')
            || raw_token.contains("导演")
            || raw_token.contains("剪辑")
            || raw_token.contains("加长")
            || raw_token.contains("修复")
            || raw_token.contains("重制");
        if chinese_edition {
            return true;
        }
        let surrounded = text[..m.start()].ends_with(['(', '（', '[', '【'])
            && text[m.end()..].starts_with([')', '）', ']', '】']);
        if surrounded {
            return true;
        }
        let before = &text[..m.start()];
        let after = text[m.end()..].trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | ']' | ')' | '）' | '】')
        });
        let prefix_has_context = before.chars().any(|c| c.is_ascii_digit())
            || contains_ascii_ci(before, "4k")
            || contains_ascii_ci(before, "uhd")
            || contains_ascii_ci(before, "bluray")
            || contains_ascii_ci(before, "blu-ray")
            || contains_ascii_ci(before, "web");
        let after_starts_year = after
            .get(..4)
            .is_some_and(|s| s.chars().all(|c| c.is_ascii_digit()))
            && after
                .get(..4)
                .and_then(|s| s.parse::<u32>().ok())
                .is_some_and(is_year_number);
        after.is_empty() || prefix_has_context || after_starts_year
    };
    for m in re_dir.find_iter(text) {
        if !edition_ok(m) {
            continue;
        }
        return Some(m.as_str().to_owned());
    }
    let re_ext = re_cell(
        &RE_ED_EXT,
        r"(?i)Extended[ .]+Edition|Extended(?:[ .]+Cut)?|Director'?s?[ .]+Cut|Uncut|UNRATED|Theatrical(?:[ .]+Cut)?|Final[ .]+Cut|Remastered|IMAX|Special[ .]+Edition",
    );
    for m in re_ext.find_iter(text) {
        if !edition_ok(m) {
            continue;
        }
        return Some(m.as_str().to_owned());
    }
    None
}

pub(crate) fn normalize_title_separators(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    for (i, &c) in chars.iter().enumerate() {
        if matches!(c, '_' | '．' | '·') {
            out.push(' ');
            continue;
        }
        if c == '.' {
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            let next = chars.get(i + 1).copied();
            let initial =
                prev.is_some_and(|p| p.is_alphabetic()) && next.is_none_or(|n| n.is_whitespace());
            let mut decimal = prev.is_some_and(|p| p.is_ascii_digit())
                && next.is_some_and(|n| n.is_ascii_digit());
            if decimal {
                let mut frac_len = 0usize;
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_digit() && frac_len <= 2 {
                    frac_len += 1;
                    j += 1;
                }
                let after = chars.get(j).copied();
                if frac_len > 2 || after.is_some_and(|c| c.is_ascii_alphabetic()) {
                    decimal = false;
                }
            }
            if initial || decimal {
                out.push('.');
            } else {
                out.push(' ');
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn strip_edition_from_title(raw: &str) -> String {
    if !has_edition_hint(raw) {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0;
    for m in edition_re().find_iter(raw) {
        let mut start = m.start();
        let mut end = m.end();
        let raw_token = m.as_str();
        let chinese_edition = raw_token.contains('版')
            || raw_token.contains("导演")
            || raw_token.contains("剪辑")
            || raw_token.contains("加长");
        let surrounded = raw[..start].ends_with(['(', '（', '[', '【'])
            && raw[end..].starts_with([')', '）', ']', '】']);
        let before_raw = &raw[..start];
        let before = before_raw.trim_end_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | '[' | '(' | '（' | '【')
        });
        let after = raw[end..].trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | ']' | ')' | '）' | '】')
        });
        // A leading word is part of the title (`Final Cut of the Gardener`).
        if before.is_empty() && !chinese_edition {
            continue;
        }
        // Labels only count after a year/quality or at the very end.
        let prefix_has_context = before.chars().any(|c| c.is_ascii_digit())
            || contains_ascii_ci(before, "4k")
            || contains_ascii_ci(before, "uhd")
            || contains_ascii_ci(before, "bluray")
            || contains_ascii_ci(before, "blu-ray")
            || contains_ascii_ci(before, "web");
        let after_starts_year = after
            .get(..4)
            .is_some_and(|s| s.chars().all(|c| c.is_ascii_digit()))
            && after
                .get(..4)
                .and_then(|s| s.parse::<u32>().ok())
                .is_some_and(is_year_number);
        if !chinese_edition
            && !surrounded
            && !after.is_empty()
            && !prefix_has_context
            && !after_starts_year
        {
            continue;
        }
        if surrounded {
            if raw[..start].ends_with('(') {
                start -= 1;
            } else if raw[..start].ends_with('（') {
                start -= '（'.len_utf8();
            } else if raw[..start].ends_with('[') {
                start -= 1;
            } else if raw[..start].ends_with('【') {
                start -= '【'.len_utf8();
            }
            if raw[end..].starts_with(')') || raw[end..].starts_with(']') {
                end += 1;
            } else if raw[end..].starts_with('）') {
                end += '）'.len_utf8();
            } else if raw[end..].starts_with('】') {
                end += '】'.len_utf8();
            }
        }
        if start < cursor {
            continue;
        }
        out.push_str(&raw[cursor..start]);
        out.push(' ');
        cursor = end;
    }
    out.push_str(&raw[cursor..]);
    out
}

fn strip_trailing_release_groups(raw: &str) -> String {
    static RE_GROUP: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_GROUP,
        r"(?i)\s*[\(\[（【]\s*(?:BD|HD|FHD|UHD|TV|WEB(?:-?DL|Rip)?|4K|2160p|1080p|1080i|720p|480p|Blu-?Ray|BDRip|REMUX|HDR(?:10\+?)?|DV|DOVI|HLG|x264|x265|H\.?26[45]|HEVC|AAC|FLAC|DDP|DTS(?:-HD)?|Atmos|TrueHD|10bit|Extended(?:[ .]+(?:Cut|Edition))?|Director'?s?[ .]+Cut|Uncut|UNRATED|Remastered|IMAX|Special[ .]+Edition|Miniseries|Limited Series|迷你剧|蓝光|高清|超清|国粤英三语|国语中字|中英字幕|简繁|简中|繁中|中字)\s*[\)\]）】]\s*$",
    );
    let mut out = raw.to_owned();
    for _ in 0..4 {
        let Some(m) = re.find(&out) else { break };
        out.truncate(m.start());
    }
    out
}

fn clean_candidate(raw: &str, fallback_on_empty: bool) -> Option<String> {
    static EMPTY_BRACKETS: OnceLock<Regex> = OnceLock::new();
    let empty_brackets = re_cell(&EMPTY_BRACKETS, r"[\(\[【（]\s*[\)\]】）]");

    let raw = strip_emoji(raw);
    static FILE_SIZE_TAG: OnceLock<Regex> = OnceLock::new();
    let file_size_re = re_cell(
        &FILE_SIZE_TAG,
        r"(?i)\s*[\[【(（]\s*\d+(?:\.\d+)?\s*[KMGT]i?B?\s*[\]】)）]\s*$",
    );
    let raw = if maybe_file_size_text(&raw) {
        file_size_re.replace(&raw, "").into_owned()
    } else {
        raw
    };
    let replaced = normalize_title_separators(&raw);
    let edition_removed = strip_edition_from_title(&replaced);
    let without_ed: &str = if edition_removed != replaced {
        &edition_removed
    } else {
        &replaced
    };
    let noise_removed;
    let without_noise: &str = if replaced.chars().any(is_cjk_ideograph) {
        noise_removed = title_noise_re().replace_all(without_ed, " ").into_owned();
        &noise_removed
    } else {
        without_ed
    };
    let mut cleaned = empty_brackets.replace_all(without_noise, " ").into_owned();
    cleaned = strip_trailing_release_groups(&cleaned);
    cleaned = normalize_spaces(&cleaned);
    let trimmed = trim_title_punct(&cleaned).trim_end().to_owned();
    if !trimmed.is_empty() {
        return Some(trimmed);
    }
    if fallback_on_empty {
        let mut prior = empty_brackets.replace_all(&replaced, " ").into_owned();
        prior = normalize_spaces(&prior);
        let prior = trim_title_punct(&prior).trim_end().to_owned();
        if !prior.is_empty() {
            return Some(prior);
        }
    }
    None
}

fn split_mixed_token(token: &str) -> Vec<String> {
    let mut has_cjk = false;
    let mut has_latin = false;
    for c in token.chars() {
        if is_cjk_ideograph(c) || super::tokens::is_kana(c) {
            has_cjk = true;
        } else if c.is_ascii_alphabetic() {
            has_latin = true;
        }
    }
    let latin_count = token.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if !(has_cjk && has_latin) || latin_count < 2 {
        return vec![token.to_owned()];
    }
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_is_latin: Option<bool> = None;
    for c in token.chars() {
        let cls = if is_cjk_ideograph(c) || super::tokens::is_kana(c) {
            Some(false)
        } else if c.is_ascii_alphabetic() {
            Some(true)
        } else {
            None
        };
        if let Some(is_latin) = cls {
            if current_is_latin.is_some_and(|prev| prev != is_latin) && !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            current_is_latin = Some(is_latin);
            current.push(c);
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    if out.is_empty() {
        vec![token.to_owned()]
    } else {
        out
    }
}

fn split_script_groups(chunk: &str) -> Vec<String> {
    let raw_tokens: Vec<&str> = chunk.split_whitespace().collect();
    if raw_tokens.is_empty() {
        return Vec::new();
    }
    let mut tokens: Vec<String> = Vec::new();
    for token in raw_tokens {
        tokens.extend(split_mixed_token(token));
    }
    let token_refs: Vec<&str> = tokens.iter().map(|s| s.as_str()).collect();
    let any_family = token_refs.iter().any(|t| token_script_family(t).is_some());
    if !any_family {
        return vec![token_refs.join(" ")];
    }
    let mut groups: Vec<(ScriptFamily, Vec<&str>)> = Vec::new();
    let mut pending: Vec<&str> = Vec::new();
    for token in token_refs {
        match token_script_family(token) {
            None => {
                if let Some((_, parts)) = groups.last_mut() {
                    parts.push(token);
                } else {
                    pending.push(token);
                }
            }
            Some(family) => {
                let roman_suffix = matches!(
                    token.to_ascii_uppercase().as_str(),
                    "II" | "III" | "IV" | "V" | "VI" | "VII" | "VIII" | "IX" | "X"
                );
                if roman_suffix {
                    if let Some((_, parts)) = groups.last_mut() {
                        if parts.last().is_some_and(|last| contains_han(last)) {
                            parts.push(token);
                            continue;
                        }
                    }
                }
                if let Some((last_family, parts)) = groups.last_mut() {
                    if *last_family == family && family != ScriptFamily::Mixed {
                        parts.push(token);
                        continue;
                    }
                }
                let mut parts = Vec::new();
                if !pending.is_empty() {
                    parts.append(&mut pending);
                }
                parts.push(token);
                groups.push((family, parts));
            }
        }
    }
    let mut strings: Vec<String> = groups
        .into_iter()
        .map(|(_, parts)| parts.join(" "))
        .collect();
    if strings.is_empty() {
        return vec![pending.join(" ")];
    }
    // Ensure a Chinese (Han) candidate is first while preserving the order
    // of the remaining candidates.
    if let Some(first_han) = strings.iter().position(|s| contains_han(s)) {
        if first_han > 0 {
            let candidate = strings.remove(first_han);
            strings.insert(0, candidate);
        }
    }
    strings
}

fn maybe_file_size_text(s: &str) -> bool {
    (s.contains(']') || s.contains('）') || s.contains(')'))
        && s.bytes()
            .any(|b| matches!(b, b'K' | b'k' | b'M' | b'm' | b'G' | b'g' | b'T' | b't'))
}

pub(crate) fn split_title_candidates(region: &str) -> Vec<String> {
    static FILE_SIZE_TAG: OnceLock<Regex> = OnceLock::new();
    let file_size_re = re_cell(
        &FILE_SIZE_TAG,
        r"(?i)\s*[\[【(（]\s*\d+(?:\.\d+)?\s*[KMGT]i?B?\s*[\]】)）]\s*$",
    );
    let emoji_stripped = strip_emoji(region);
    let without_size = if maybe_file_size_text(&emoji_stripped) {
        file_size_re.replace(&emoji_stripped, "").into_owned()
    } else {
        emoji_stripped
    };
    let normalized = normalize_title_separators(&without_size);
    let mut raw_candidates: Vec<String> = Vec::new();
    if normalized.contains('/') || normalized.contains('／') {
        for chunk in normalized.split(['/', '／']) {
            let cleaned = normalize_spaces(chunk);
            if cleaned.is_empty() {
                continue;
            }
            // Slash-separated chunks are already distinct title candidates.
            raw_candidates.push(cleaned);
        }
    } else {
        let cleaned = normalize_spaces(&normalized);
        if cleaned.is_empty() {
            return Vec::new();
        }
        raw_candidates.extend(split_script_groups(&cleaned));
    }
    let mut cleaned: Vec<String> = Vec::new();
    for raw in raw_candidates {
        if let Some(c) = clean_candidate(&raw, true) {
            cleaned.push(c);
        }
    }
    if cleaned.len() > 1 {
        cleaned.retain(|c| {
            let replaced = normalize_title_separators(c);
            let without = title_noise_re().replace_all(&replaced, " ");
            !normalize_spaces(&without).trim().is_empty()
        });
    }
    // Put the first Han candidate first, then de-duplicate case-insensitively.
    if let Some(first_han) = cleaned.iter().position(|s| contains_han(s)) {
        if first_han > 0 {
            let candidate = cleaned.remove(first_han);
            cleaned.insert(0, candidate);
        }
    }
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let push_unique = |out: &mut Vec<String>, seen: &mut Vec<String>, c: String| {
        let key = lowercase_key(&c);
        if !seen.contains(&key) {
            seen.push(key);
            out.push(c);
        }
    };
    for c in cleaned {
        let suffix_trimmed = c
            .strip_suffix("续篇")
            .or_else(|| c.strip_suffix(" 续"))
            .map(|base| base.trim_end_matches([' ', '-', '·']).to_owned())
            .filter(|base| !base.is_empty());
        let version_base = ["电影版", "纪录片", "新版", "重制版", "老版"]
            .iter()
            .find_map(|suffix| {
                c.strip_suffix(suffix).map(|base| {
                    base.trim_end_matches([' ', '-', '·', '.', '_', '：', ':'])
                        .to_owned()
                })
            })
            .filter(|base| !base.is_empty());
        push_unique(&mut out, &mut seen, c);
        if let Some(base) = suffix_trimmed {
            push_unique(&mut out, &mut seen, base);
        }
        if let Some(base) = version_base {
            push_unique(&mut out, &mut seen, base);
        }
    }
    out
}

pub(crate) struct YearExtract {
    pub year: Option<u16>,
    pub remaining: String,
}

fn starts_with_version_tag(rest: &str) -> bool {
    static RE_LANG_TAG: OnceLock<Regex> = OnceLock::new();
    let lang_tag = re_cell(
        &RE_LANG_TAG,
        r"^(?:双音轨|三音轨|多音轨|(?:[国粤英日韩中法德西意俄泰港台美越印尼语語文]{1,6})(?:音轨|双语|三语|多语|双字|中字|字幕|配音))",
    );
    if lang_tag.is_match(rest.trim_start()) {
        return true;
    }
    const TAGS: [&str; 30] = [
        "修复版",
        "修复",
        "数码修复",
        "4K修复",
        "4k修复",
        "超清版",
        "蓝光版",
        "高清版",
        "完整版",
        "无水印版",
        "收藏版",
        "版",
        "国语版",
        "粤语版",
        "双语版",
        "合集版",
        "完整版",
        "未删减版",
        "高清版",
        "珍藏版",
        "抢先版",
        "加更版",
        "纯享版",
        "更新版",
        "正式版",
        "导演剪辑版",
        "加长版",
        "重制版",
        "终极剪辑版",
        "剪辑版",
    ];
    TAGS.iter().any(|tag| rest.starts_with(tag))
}

/// Remove the year from a title region.
pub(crate) fn extract_year(region: &str) -> YearExtract {
    static YEAR: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&YEAR, r"(?:19|20)\d{2}");
    let bytes = region.as_bytes();
    let mut candidates: Vec<(usize, usize, u16)> = Vec::new();
    for m in re.find_iter(region) {
        let start = m.start();
        let end = m.end();
        let before_is_digit = start > 0 && bytes.get(start - 1).is_some_and(|b| b.is_ascii_digit());
        let after_is_digit = bytes.get(end).is_some_and(|b| b.is_ascii_digit());
        if before_is_digit || after_is_digit {
            continue;
        }
        let Ok(year) = m.as_str().parse::<u32>() else {
            continue;
        };
        if !is_year_number(year) {
            continue;
        }
        let next_char = region[end..].chars().next();
        if next_char.is_some_and(is_cjk_ideograph) {
            if next_char != Some('年') {
                if !starts_with_version_tag(&region[end..]) {
                    continue;
                }
            } else {
                let after_nen = region[end + '年'.len_utf8()..].chars().next();
                if after_nen.is_some_and(|c| is_cjk_ideograph(c) && !c.is_whitespace()) {
                    continue;
                }
            }
        }
        let before_trim = region[..start].trim_end();
        let after_trim = region[end..].trim_start();
        let before_word = before_trim
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || is_cjk_ideograph(c));
        let after_word = after_trim
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || is_cjk_ideograph(c));
        let after_is_version = starts_with_version_tag(after_trim) || {
            let low = after_trim.to_lowercase();
            low.starts_with("extended")
                || low.starts_with("director")
                || low.starts_with("cut")
                || low.starts_with("uncut")
                || low.starts_with("unrated")
                || low.starts_with("remastered")
                || low.starts_with("final cut")
                || low.starts_with("imax")
                || low.starts_with("special edition")
                || low.starts_with("theatrical")
        };
        let before_lower = before_trim.to_lowercase();
        let dangling_phrase = [" of", " in", " the", " to", " from", " at", " on"]
            .iter()
            .any(|w| before_lower.ends_with(w))
            || before_trim.ends_with('的')
            || before_trim.ends_with('之');
        if before_word && (dangling_phrase || (after_word && !after_is_version)) {
            continue;
        }
        candidates.push((start, end, year as u16));
    }
    if candidates.is_empty() {
        return YearExtract {
            year: None,
            remaining: region.to_owned(),
        };
    }
    let (start, end, year) = *candidates.last().unwrap();
    let before = &region[..start];
    let after = &region[end..];
    let wrapped = before
        .trim_end()
        .chars()
        .next_back()
        .is_some_and(|c| matches!(c, '(' | '[' | '【' | '（' | '《'))
        && after
            .trim_start()
            .chars()
            .next()
            .is_some_and(|c| matches!(c, ')' | ']' | '】' | '）' | '》'));
    let followed_by_nen = after.trim_start().starts_with('年');
    let leading_only = before
        .trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, '(' | '[' | '【' | '（' | '-' | '.' | '_')
        })
        .is_empty();
    let after_has_title = after
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | ')'
                        | '['
                        | ']'
                        | '【'
                        | '】'
                        | '（'
                        | '）'
                        | '-'
                        | '.'
                        | '_'
                        | '/'
                        | ','
                        | '，'
                )
        })
        .chars()
        .any(|c| c.is_alphanumeric() || is_cjk_ideograph(c));
    let after_without_noise = title_noise_re().replace_all(after, " ");
    let after_still_has_title = after_without_noise
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | ')'
                        | '['
                        | ']'
                        | '【'
                        | '】'
                        | '（'
                        | '）'
                        | '-'
                        | '.'
                        | '_'
                        | '/'
                        | ','
                        | '，'
                )
        })
        .chars()
        .any(|c| c.is_alphanumeric() || is_cjk_ideograph(c));
    let is_leading_alone = leading_only
        && !wrapped
        && !followed_by_nen
        && (!after_has_title || !after_still_has_title)
        && candidates.len() == 1;
    if is_leading_alone {
        // A lone year at the very start is itself the title, e.g. `2274`.
        return YearExtract {
            year: None,
            remaining: region.to_owned(),
        };
    }
    let trimmed_after = after.trim_start();
    let mut after = if trimmed_after.starts_with('年') || trimmed_after.starts_with('号') {
        &trimmed_after[trimmed_after
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(0)..]
    } else {
        trimmed_after
    };
    if let Some(rest) = after.strip_prefix('版') {
        after = rest;
    }
    let mut out = String::with_capacity(region.len());
    out.push_str(before);
    out.push(' ');
    out.push_str(after);
    YearExtract {
        year: Some(year),
        remaining: out,
    }
}

pub(crate) struct ExtractedTitles {
    pub titles: Vec<String>,
    pub year: Option<u16>,
    pub edition: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_script_candidates_chinese_first() {
        let r = extract_titles_from_region("远星纪元2.The.Farstar.Era.II");
        assert_eq!(r.titles, vec!["远星纪元2", "The Farstar Era II"]);
    }

    #[test]
    fn year_extraction_examples() {
        assert_eq!(extract_year("2012.2009").year, Some(2009));
        assert_eq!(extract_year("Glass Harbor 2091 2017").year, Some(2017));
        assert_eq!(extract_year("2003 A Reef Voyage 1968").year, Some(1968));
        assert_eq!(extract_year("2274.2019").year, Some(2019));
        assert_eq!(extract_year("2274").year, None);
        let ye = extract_year("2003 A Reef Voyage");
        assert_eq!(ye.year, Some(2003));
    }

    #[test]
    fn chinese_rating_marker_is_removed() {
        let stripped = strip_folder_annotations("远星纪元 [\u{8c46}\u{74e3}8.5]");
        assert_eq!(stripped.trim(), "远星纪元");
    }
}
