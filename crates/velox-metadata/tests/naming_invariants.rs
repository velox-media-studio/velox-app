#![allow(
    clippy::needless_bool,
    clippy::manual_is_multiple_of,
    clippy::regex_creation_in_loops,
    clippy::type_complexity
)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use velox_metadata::{parse_folder, Numbering, ParsedKind, ParsedMedia, TitleOrigin};
use velox_model::library::FolderKind;

#[path = "naming_support/mod.rs"]
mod naming_support;

#[derive(Default, Debug)]
struct Counts {
    check1: usize,
    check2: usize,
    check3: usize,
    check4: usize,
    check5: usize,
    check6: usize,
    check7: usize,
    check8: usize,
    check9: usize,
    check10: usize,
    check11: usize,
    check12: usize,
    files: usize,
    mutants: usize,
}

fn title_norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn contains_han(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF))
}

fn first_title(media: &ParsedMedia) -> &str {
    media.titles.first().map(|t| t.text.as_str()).unwrap_or("")
}

fn balanced_and_clean_title(title: &str) -> bool {
    let pairs = [
        ('(', ')'),
        ('（', '）'),
        ('[', ']'),
        ('【', '】'),
        ('「', '」'),
        ('『', '』'),
        ('《', '》'),
    ];
    for (open, close) in pairs {
        let mut depth = 0i32;
        for c in title.chars() {
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
        }
        if depth != 0 {
            return false;
        }
    }
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return false;
    }
    let last = trimmed.chars().next_back().unwrap();
    if last.is_whitespace()
        || matches!(
            last,
            '-' | '_'
                | '.'
                | ':'
                | '：'
                | ','
                | '，'
                | '、'
                | '·'
                | '/'
                | '\\'
                | '|'
                | '('
                | '（'
                | '['
                | '【'
                | '「'
                | '『'
                | '《'
        )
    {
        return false;
    }
    true
}

fn role_word_only(title: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell_inv(
        &RE,
        r"(?i)^(?:(?:sps?|cm|ncop|nced|pv|menu|ova|oad|scans?|extras?|featurettes?|trailers?|samples?|特典|预告片?|预告花絮|片花|片头曲|片尾曲|mv|花絮|幕后|合集|全集|总集篇|特别篇|番外|先导片?|制作特辑|特辑|正片|宣传|片段|全|话|話|集|期|第|\d+))+$",
    );
    let compact: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '第')
        .flat_map(|c| c.to_lowercase())
        .collect();
    if compact.is_empty() {
        return false;
    }
    let has_role = compact.chars().any(|c| !c.is_ascii_digit());
    has_role && re.is_match(&compact)
}

fn re_cell_inv(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap())
}

fn int_to_cn(n: u32) -> String {
    let digits = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    if n < 10 {
        return digits[n as usize].to_owned();
    }
    if n < 20 {
        return format!(
            "十{}",
            if n % 10 == 0 {
                String::new()
            } else {
                digits[(n % 10) as usize].to_owned()
            }
        );
    }
    if n < 100 {
        let tens = n / 10;
        let ones = n % 10;
        return format!(
            "{}{}{}",
            digits[tens as usize],
            "十",
            if ones == 0 {
                String::new()
            } else {
                digits[ones as usize].to_owned()
            }
        );
    }
    n.to_string()
}

fn numbering_marker_in_title(media: &ParsedMedia) -> bool {
    let title = first_title(media);
    let lower = title.to_lowercase();
    let standalone_final = matches!(
        lower.trim(),
        "最终季"
            | "最終季"
            | "最终章"
            | "最終章"
            | "final season"
            | "the final season"
            | "final chapters"
            | "the final chapters"
    );
    if media.final_season
        && !standalone_final
        && (title.contains("最终季") || title.contains("最終季") || lower.contains("final season"))
    {
        return true;
    }
    let (season, episodes) = match &media.numbering {
        Numbering::Season {
            season, episodes, ..
        } => (Some(*season), episodes.clone()),
        Numbering::Running { episodes } => (None, episodes.clone()),
        Numbering::Date { season, .. } | Numbering::MonthDay { season, .. } => {
            (*season, Vec::new())
        }
        _ => (None, Vec::new()),
    };
    if let Some(s) = season {
        let cn = int_to_cn(s);
        let markers = [
            format!("第{s}季"),
            format!("第{s}部"),
            format!("第{cn}季"),
            format!("第{cn}部"),
            format!("season {s}"),
            format!("series {s}"),
            format!("s{s:02}"),
            format!("{}st season", s),
            format!("{}nd season", s),
            format!("{}rd season", s),
            format!("{}th season", s),
        ];
        for m in markers {
            if m.starts_with('s') {
                if lower
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|w| w == m)
                {
                    return true;
                }
            } else if lower.contains(&m) {
                return true;
            }
        }
    }
    for ep in episodes {
        let cn = int_to_cn(ep);
        if title.contains(&format!("第{ep}集"))
            || title.contains(&format!("第{ep}话"))
            || title.contains(&format!("第{ep}話"))
            || title.contains(&format!("第{ep}期"))
            || title.contains(&format!("第{ep}回"))
            || title.contains(&format!("第{cn}集"))
            || title.contains(&format!("第{cn}话"))
            || title.contains(&format!("第{cn}話"))
            || title.contains(&format!("第{cn}期"))
            || title.contains(&format!("第{cn}回"))
        {
            return true;
        }
    }
    false
}

fn numeric_half_eaten(file_name: &str, media: &ParsedMedia) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell_inv(
        &RE,
        r"(\d{2,})\s*(?:大结局|最终话|最終話|完结|完|全集|合集)",
    );
    let stem = match file_name.rfind('.') {
        Some(pos) if pos > 0 => &file_name[..pos],
        _ => file_name,
    };
    let Some(cap) = re.captures(stem) else {
        return false;
    };
    let num_str = cap.get(1).unwrap().as_str();
    let full: u32 = num_str.parse().unwrap_or(0);
    let eps = match &media.numbering {
        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => episodes.clone(),
        _ => Vec::new(),
    };
    if eps.len() == 1 && eps[0] < full && num_str.starts_with(&eps[0].to_string()) {
        return true;
    }
    false
}

fn nearest_work_segment(folder: &str) -> Option<&str> {
    static SEASON_RE: OnceLock<Regex> = OnceLock::new();
    let season_re = SEASON_RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:s\d{1,2}|season\s*\d+|series\s*\d+|specials?|sp|sps|第\s*[0-9零〇一二两三四五六七八九十百]+\s*[季部]|.*\d(?:st|nd|rd|th)\s*season|.*(?:最终季|final season))$").unwrap()
    });
    for seg in folder.split('/').rev() {
        let t = seg.trim();
        if t.is_empty() {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        let is_season = season_re.is_match(t);
        let is_category = matches!(
            lower.as_str(),
            "电影"
                | "movies"
                | "movie"
                | "电视剧"
                | "剧集"
                | "动漫"
                | "动画"
                | "番剧"
                | "综艺"
                | "国产剧"
                | "欧美剧"
                | "美剧"
                | "英剧"
                | "韩剧"
                | "日剧"
                | "日番"
                | "新番"
                | "港台剧"
                | "海外剧"
                | "纪录片"
                | "tv"
                | "shows"
                | "series"
                | "anime"
                | "downloads"
                | "download"
                | "下载"
                | "网盘"
                | "追剧"
                | "追番"
                | "追番中"
                | "已看"
                | "未整理"
                | "来自分享"
                | "分享"
                | "手机备份"
                | "家庭录像"
                | "混合"
                | "我的电影"
                | "待看"
                | "未看"
                | "片库"
                | "合集"
                | "喜剧合集"
                | "动画电影"
                | "电影分享"
                | "按字母"
                | "剧"
                | "extras"
                | "extra"
                | "featurettes"
                | "featurette"
                | "特典映像"
                | "映像特典"
                | "特典影像"
                | "メイキング"
                | "making"
                | "making of"
                | "behind the scenes"
                | "behindthescenes"
                | "behind_the_scenes"
                | "年份"
                | "films"
                | "film"
                | "硬盘"
                | "trailers"
                | "trailer"
                | "sample"
                | "samples"
                | "sp"
                | "sps"
                | "cm"
                | "scans"
                | "scan"
                | "花絮"
                | "预告"
                | "预告花絮"
                | "幕后"
                | "特典"
                | "花絮特典"
                | "subs"
                | "subtitles"
                | "a-m"
                | "n-z"
        ) || (t
            .chars()
            .all(|c| !c.is_ascii_punctuation() && !c.is_whitespace())
            && ["片名", "标题", "命名"].iter().any(|w| {
                t.contains(w)
                    && !(t == *w
                        || t.strip_prefix(w).is_some_and(|rest| {
                            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric())
                        }))
            }))
            || t.len() == 4 && t.chars().all(|c| c.is_ascii_digit())
            || (t.len() == 3
                && t.as_bytes()[1] == b'-'
                && t.as_bytes()[0].is_ascii_alphabetic()
                && t.as_bytes()[2].is_ascii_alphabetic());
        if is_category || is_season {
            continue;
        }
        return Some(t);
    }
    None
}

fn chinese_folder_primary_failed(media: &ParsedMedia, folder: &str) -> bool {
    let Some(seg) = nearest_work_segment(folder) else {
        return false;
    };
    let seg = {
        static TRAILING_SEASON: OnceLock<Regex> = OnceLock::new();
        let re = TRAILING_SEASON.get_or_init(|| {
            Regex::new(r"(?i)\s*(?:第\s*[0-9零〇一二两三四五六七八九十百]+\s*[季部]|\d{1,2}(?:st|nd|rd|th)\s*season|season\s*\d{1,2}|s\d{1,2}|最终季|最終季|final\s*season)$").unwrap()
        });
        re.replace(seg, "").trim().to_owned()
    };
    if !contains_han(&seg) {
        return false;
    }
    let title = first_title(media);
    let title_has_foreign_alpha = title
        .chars()
        .any(|c| c.is_alphabetic() && !contains_han(&c.to_string()));
    title_has_foreign_alpha && !contains_han(title)
}

fn dangling_fragment(title: &str, folder: &str) -> bool {
    let t = title.trim();
    let lower = t.to_lowercase();
    let segs: Vec<String> = folder.split('/').map(|s| s.trim().to_lowercase()).collect();
    let source_has = |fragment: &str, prefix: bool| {
        segs.iter().any(|seg| {
            if prefix {
                seg.starts_with(fragment)
            } else {
                seg.ends_with(fragment)
            }
        })
    };
    let prefixes: [(&str, bool); 5] = [
        ("的", true),
        ("之", true),
        ("of ", true),
        ("the end ", true),
        ("the end", true),
    ];
    for (p, _) in prefixes {
        if lower.starts_with(p) && !source_has(p, true) {
            return true;
        }
    }
    let suffixes: [(&str, bool); 5] = [
        ("的", false),
        ("之", false),
        (" of", false),
        (" the end", false),
        ("the end", false),
    ];
    for (s, _) in suffixes {
        if lower.ends_with(s) && !source_has(s, false) {
            return true;
        }
    }
    false
}

fn test_normalize_fullwidth(s: &str) -> String {
    s.chars()
        .map(|c| {
            let code = c as u32;
            if (0xFF10..=0xFF19).contains(&code)
                || (0xFF21..=0xFF3A).contains(&code)
                || (0xFF41..=0xFF5A).contains(&code)
            {
                char::from_u32(code - 0xFEE0).unwrap_or(c)
            } else if c == '\u{3000}' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn explicit_episode_marker(file: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell_inv(
        &RE,
        r"(?i)(?:第\s*\d{1,4}\s*[集话話回]|(?:^|[^A-Za-z0-9])EP[ ._-]?\d{1,4}(?:$|[^A-Za-z0-9])|(?:^|[^A-Za-z0-9])S\d{1,2}[ ._-]?E\d{1,4})",
    );
    let normalized = test_normalize_fullwidth(file);
    re.is_match(&normalized)
}

fn episode_continuity_ok(file: &str, media: &ParsedMedia) -> bool {
    let eps = match &media.numbering {
        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => episodes.clone(),
        _ => return true,
    };
    if eps.len() <= 1 {
        return true;
    }
    if eps.windows(2).all(|w| w[1] == w[0] + 1) {
        return true;
    }
    let normalized = test_normalize_fullwidth(file);
    let stem = split_ext(&normalized).0;
    let mut explicit: Vec<u32> = Vec::new();
    static RE_E: OnceLock<Regex> = OnceLock::new();
    for cap in re_cell_inv(&RE_E, r"(?i)E(\d{1,4})").captures_iter(stem) {
        if let Ok(v) = cap[1].parse::<u32>() {
            explicit.push(v);
        }
    }
    static RE_X: OnceLock<Regex> = OnceLock::new();
    for cap in re_cell_inv(&RE_X, r"(?i)(?:^|[^0-9A-Za-z])(\d{1,2})x(\d{1,4})").captures_iter(stem)
    {
        if let Ok(v) = cap[2].parse::<u32>() {
            explicit.push(v);
        }
    }
    static RE_CN_LIST: OnceLock<Regex> = OnceLock::new();
    for cap in re_cell_inv(
        &RE_CN_LIST,
        r"第\s*([0-9零〇一二两三四五六七八九十百、,，和\-~\s]+?)\s*[集话話回期]",
    )
    .captures_iter(stem)
    {
        static RE_NUM: OnceLock<Regex> = OnceLock::new();
        for num in re_cell_inv(&RE_NUM, r"\d{1,4}").find_iter(&cap[1]) {
            if let Ok(v) = num.as_str().parse::<u32>() {
                explicit.push(v);
            }
        }
    }
    eps.iter().all(|v| explicit.contains(v))
}

fn has_episode_number(media: &ParsedMedia) -> bool {
    match &media.numbering {
        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
            !episodes.is_empty()
        }
        _ => false,
    }
}

fn folder_segments(folder: &str) -> Vec<&str> {
    folder
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_series_category(seg: &str) -> bool {
    let key = seg.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "电视剧"
            | "剧集"
            | "动漫"
            | "动画"
            | "番剧"
            | "综艺"
            | "国产剧"
            | "欧美剧"
            | "美剧"
            | "英剧"
            | "韩剧"
            | "日剧"
            | "日番"
            | "新番"
            | "港台剧"
            | "海外剧"
            | "港剧"
            | "台剧"
            | "泰剧"
            | "日韩剧"
            | "韩日剧"
            | "日韩"
            | "国产"
            | "欧美"
            | "剧"
            | "追剧"
            | "追番"
            | "追番中"
            | "tv"
            | "tv shows"
            | "tvshows"
            | "shows"
            | "show"
            | "series"
            | "anime"
            | "variety"
            | "documentary"
            | "documentaries"
            | "docuseries"
            | "纪录片"
            | "记录片"
    )
}

fn is_movie_category(seg: &str) -> bool {
    let key = seg.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "电影" | "movies" | "movie" | "片库" | "待看" | "未看" | "电影分享" | "动画电影" | "单片"
    ) || key.contains("电影")
}

fn has_date_like_code(stem: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    re_cell_inv(&RE, r"(?:^|[^0-9])(?:\d{6}|\d{8})(?:$|[^0-9])").is_match(stem)
}

fn stem_says_movie(file: &str) -> bool {
    let normalized = test_normalize_fullwidth(file);
    let stem = split_ext(&normalized).0;
    if stem.contains("剧场版") || stem.contains("电影版") {
        return true;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    re_cell_inv(&RE, r"(?i)(?:^|[^A-Za-z0-9])movie(?:$|[^A-Za-z0-9])").is_match(stem)
}

fn title_differs_from_folder(folder: &str, media: &ParsedMedia) -> bool {
    let tkey = title_norm(first_title(media));
    if tkey.is_empty() {
        return false;
    }
    folder_segments(folder).iter().all(|seg| {
        let k = title_norm(seg);
        k.is_empty() || (!k.contains(&tkey) && !tkey.contains(&k))
    })
}

fn marker_only_title(title: &str) -> bool {
    static NOISE: OnceLock<Regex> = OnceLock::new();
    static MARKS: OnceLock<Regex> = OnceLock::new();
    let t = title.trim();
    if t.is_empty() {
        return false;
    }
    let noise = re_cell_inv(
        &NOISE,
        r"TC抢先版|超前点映|合集版|珍藏版|完整版|未删减版|导演剪辑版|加长版|(?:4K|4k|数码|数字)?修复版|(?:4K|4k|数码|数字)?修复(?:[\s._\-\[\]\(\)【】：:]+|$)|超清版|高清版|蓝光版|无水印版|收藏版|国语版|粤语版|双语版|抢先版|加更版|纯享版|更新版|正式版|(?:双音轨|三音轨|多音轨|(?:[国粤英日韩中法德西意俄泰港台美越印尼语語文]{1,6})(?:音轨|双语|三语|多语|双字|中字|字幕|配音))|简繁字幕|简繁内封|特效字幕|外挂字幕|简中|繁中|中字|国语|粤语|韩语|简繁|中英|双语|字幕|内嵌|嵌字|无水印|未删减|高码率|高清|超清|蓝光|先导片|完结",
    ).replace_all(t, " ");
    let marks = re_cell_inv(
        &MARKS,
        r"(?i)(?:第\s*[0-9零〇一二两兩三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰]+\s*[季部集话話回期]|全\s*\d+\s*[集话話期]|S\d{1,2}(?:[ ._-]*(?:EP|E)[ ._-]?\d{1,4})?|(?:Season|Series|Staffel|Saison|Temporada|Stagione|Seizoen|Sezon|Сезон|시즌|Phan|Musim)(?:[ ._-]*[0-9]{1,2})?|\d{1,2}[ ._-]*(?:Season|Series|Staffel|Saison|Temporada|Stagione|Seizoen|Sezon|Сезон|시즌)|\d{1,4}\s*(?:화|회|Tap|Tập|Folge|Staffel|Season|Saison|Sezon)|(?:Episode|Ep\.?|Folge|Capítulo|Capitulo|Cap\.?|Episódio|Episodio|Puntata|Серия|Tập|Aflevering|Odcinek|Bölüm|Bolum)(?:[ ._-]*\d{1,4})?|最终季|最終季|最终章|最終章|(?:The[ ._-]+)?Final[ ._-]+(?:Season|Chapters)|OVA|OAD|SP\d*|大结局|完结|完|番外篇?|特别篇|特別篇|预告片?|先导片?|花絮|幕后|特典|总集篇|正片|加更版|纯享版|会员版|修复版?|超清版?|高清版?|蓝光版?|收藏版|完整版|无水印版?|\d{3,4}[pi]|4K|4k|UHD|HDR10\+?|HEVC|AVC|x26[45]|WEB-?DL|WEBRip|Blu-?Ray|BDRip|REMUX|HDTV|DVD)",
    ).replace_all(&noise, " ");
    marks.chars().all(|c| !c.is_alphanumeric())
}

fn parse_cn_value(token: &str) -> Option<u32> {
    if token.is_empty() || token.chars().all(|c| c.is_ascii_digit()) {
        return token.parse::<u32>().ok();
    }
    let mut total = 0u32;
    let mut current = 0u32;
    let mut saw = false;
    for ch in token.chars() {
        let digit = match ch {
            '零' | '〇' => Some(0),
            '一' | '壹' => Some(1),
            '二' | '两' | '兩' | '贰' | '貳' => Some(2),
            '三' | '叁' | '參' => Some(3),
            '四' | '肆' => Some(4),
            '五' | '伍' => Some(5),
            '六' | '陆' | '陸' => Some(6),
            '七' | '柒' => Some(7),
            '八' | '捌' => Some(8),
            '九' | '玖' => Some(9),
            _ => None,
        };
        if let Some(d) = digit {
            current = d;
            saw = true;
            continue;
        }
        match ch {
            '十' | '拾' => {
                total += if current == 0 { 1 } else { current } * 10;
                current = 0;
                saw = true;
            }
            '百' | '佰' => {
                total += if current == 0 { 1 } else { current } * 100;
                current = 0;
                saw = true;
            }
            _ => return None,
        }
    }
    saw.then_some(total + current)
}

fn cn_tokens_in(stem: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut current = String::new();
    let is_cn_char =
        |c: char| "零〇一二两兩三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰".contains(c);
    for ch in stem.chars().chain(std::iter::once(' ')) {
        if is_cn_char(ch) {
            current.push(ch);
        } else if !current.is_empty() {
            if let Some(v) = parse_cn_value(&current) {
                out.push(v);
            }
            current.clear();
        }
    }
    out
}

fn digit_runs_in(stem: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in stem.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_digit() {
            current.push(ch);
        } else if !current.is_empty() {
            if let Ok(v) = current.parse::<u32>() {
                out.push(v);
            }
            current.clear();
        }
    }
    out
}

fn digit_run_strings_in(stem: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in stem.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_digit() {
            current.push(ch);
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    out
}

fn title_digits_attached_allow(stem: &str, media: &ParsedMedia, value: u32) -> bool {
    let title = first_title(media);
    let title_digits: String = title.chars().filter(|c| c.is_ascii_digit()).collect();
    if title_digits.is_empty() {
        return false;
    }
    let value_digits = value.to_string();
    let run_strings = digit_run_strings_in(stem);
    run_strings.iter().any(|run| {
        if !run.starts_with(&title_digits) || run.len() <= title_digits.len() {
            return false;
        }
        let suffix = &run[title_digits.len()..];
        suffix.starts_with('0')
            && suffix.parse::<u32>().ok() == Some(value)
            && suffix.ends_with(&value_digits)
    })
}

fn name_has_season_marker(stem: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell_inv(
        &RE,
        r"(?i)(?:^|[^A-Za-z0-9])S\d{1,2}|Season[ ._-]*\d|Series[ ._-]*\d|Staffel|Saison|Temporada|Stagione|Seizoen|Sezon|Сезон|시즌|Phần|Phan|Musim|第\s*[0-9零〇一二两兩三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰]+\s*[季部]",
    );
    re.is_match(stem)
}

fn range_or_collection_allow(stem: &str, value: u32, runs: &[u32]) -> bool {
    static COLLECTION: OnceLock<Regex> = OnceLock::new();
    static RANGE: OnceLock<Regex> = OnceLock::new();
    let collection = re_cell_inv(&COLLECTION, r"(?:全|共)\s*(\d{1,3})\s*[话話集期]");
    for cap in collection.captures_iter(stem) {
        if let Some(n) = cap.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) {
            if (1..=n).contains(&value) {
                return true;
            }
        }
    }
    let has_range = re_cell_inv(
        &RANGE,
        r"\d{1,4}\s*[-~至到]\s*(?:第|EP|E)?\s*\d{1,4}|(?i)(?:E|EP)\s*\d{1,4}\s*[-~]\s*(?:E|EP)?\s*\d{1,4}",
    )
    .is_match(stem);
    if has_range && !runs.is_empty() {
        let lo = *runs.iter().min().unwrap();
        let hi = *runs.iter().max().unwrap();
        if value >= lo && value <= hi {
            return true;
        }
    }
    false
}

/// A short meaningless file name takes `SxxExx` from its folder.
fn number_from_folder_code(folder: &str, media: &ParsedMedia) -> bool {
    let Numbering::Season {
        season, episodes, ..
    } = &media.numbering
    else {
        return false;
    };
    let code = format!("S{season:02}E{:02}", episodes.first().copied().unwrap_or(0));
    folder
        .rsplit('/')
        .next()
        .is_some_and(|last| last.to_uppercase().contains(&code))
}

/// `Part III - subtitle` numbers the part in roman digits.
fn roman_part_number(file: &str, media: &ParsedMedia) -> bool {
    let Numbering::Running { episodes } = &media.numbering else {
        return false;
    };
    let lower = test_normalize_fullwidth(file).to_lowercase();
    ["i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x"]
        .iter()
        .zip(1u32..)
        .any(|(roman, value)| {
            episodes.as_slice() == [value]
                && ["part ", "part.", "part_", "pt ", "pt."]
                    .iter()
                    .any(|word| {
                        lower
                            .split_once(&format!("{word}{roman}"))
                            .is_some_and(|(_, rest)| !rest.starts_with(['i', 'v', 'x']))
                    })
        })
}

fn numbering_numbers_present(file: &str, media: &ParsedMedia) -> bool {
    let normalized = test_normalize_fullwidth(file);
    let stem = split_ext(&normalized).0;
    let runs = digit_runs_in(stem);
    let cn_values = cn_tokens_in(stem);
    let present = |v: u32| runs.contains(&v) || cn_values.contains(&v);
    let present_ep = |v: u32| present(v) || title_digits_attached_allow(stem, media, v);
    let season_value = match &media.numbering {
        Numbering::Season { season, .. } => Some(*season),
        Numbering::Date { season, .. } | Numbering::MonthDay { season, .. } => *season,
        _ => None,
    };
    let is_date = matches!(
        media.numbering,
        Numbering::Date { .. } | Numbering::MonthDay { .. }
    );
    let has_season_marker = name_has_season_marker(stem);
    static SXXEXX: OnceLock<Regex> = OnceLock::new();
    let has_sxxexx =
        re_cell_inv(&SXXEXX, r"(?i)S\d{1,2}[ ._-]*(?:EP|E)[ ._-]?\d{1,4}").is_match(stem);
    static FINAL_LABEL: OnceLock<Regex> = OnceLock::new();
    let has_final_inference = re_cell_inv(&FINAL_LABEL, r"最終話|最终话|大结局").is_match(stem);
    let split_ok = |season: u32, ep: u32| {
        runs.iter()
            .any(|r| *r == season.saturating_mul(100).saturating_add(ep))
    };
    match &media.numbering {
        Numbering::Season {
            season, episodes, ..
        } => {
            if has_season_marker
                && !present(*season)
                && !is_date
                && !episodes.iter().any(|ep| split_ok(*season, *ep))
                && !has_sxxexx
            {
                return false;
            }
            for ep in episodes {
                if !present_ep(*ep)
                    && !split_ok(*season, *ep)
                    && !is_date
                    && !range_or_collection_allow(stem, *ep, &runs)
                    && !has_sxxexx
                    && !has_final_inference
                {
                    return false;
                }
            }
        }
        Numbering::Running { episodes } => {
            for ep in episodes {
                if !present_ep(*ep)
                    && !range_or_collection_allow(stem, *ep, &runs)
                    && !has_sxxexx
                    && !has_final_inference
                {
                    return false;
                }
            }
        }
        Numbering::Date { issue, .. } | Numbering::MonthDay { issue, .. } => {
            if let Some(issue) = issue {
                if *issue != 0
                    && !present(*issue)
                    && !range_or_collection_allow(stem, *issue, &runs)
                {
                    return false;
                }
            }
            if let Some(season) = season_value {
                if has_season_marker && !present(season) && !has_sxxexx {
                    return false;
                }
            }
        }
        Numbering::Special { number, .. } => {
            if let Some(number) = number {
                if !present(*number) && !range_or_collection_allow(stem, *number, &runs) {
                    return false;
                }
            }
        }
        Numbering::None => {}
    }
    true
}

fn marker_title_should_have_fallback(folder: &str, media: &ParsedMedia) -> bool {
    let title = first_title(media);
    if !marker_only_title(title) {
        return false;
    }
    let Some(seg) = nearest_work_segment(folder) else {
        return false;
    };
    let core = seg.split(['(', '（', '[']).next().unwrap_or(seg).trim();
    if core.is_empty() || marker_only_title(core) || marker_only_title(seg) {
        return false;
    }
    if core.chars().all(|c| !c.is_alphanumeric()) {
        return false;
    }
    true
}

fn check_one(
    folder: &str,
    file: &str,
    media: &ParsedMedia,
    skip_chinese_check: bool,
    folder_kind: FolderKind,
    folder_file_count: usize,
    counts: &mut Counts,
) {
    counts.files += 1;
    let title = first_title(media);
    if !media.titles.is_empty() && !balanced_and_clean_title(title) {
        counts.check1 += 1;
        if counts.check1 <= 8 {
            eprintln!("C1 folder={folder:?} file={file:?} title={title:?}");
        }
    }
    if role_word_only(title)
        && !(title.eq_ignore_ascii_case("menu") && media.kind == ParsedKind::Movie)
    {
        counts.check2 += 1;
        if counts.check2 <= 8 {
            eprintln!("C2 folder={folder:?} file={file:?} title={title:?}");
        }
    }
    if numeric_half_eaten(file, media) {
        counts.check3 += 1;
        if counts.check3 <= 8 {
            eprintln!(
                "C3 folder={folder:?} file={file:?} title={title:?} num={:?}",
                media.numbering
            );
        }
    }
    if numbering_marker_in_title(media) {
        counts.check4 += 1;
        if counts.check4 <= 8 {
            eprintln!(
                "C4 folder={folder:?} file={file:?} title={title:?} num={:?}",
                media.numbering
            );
        }
    }
    if !skip_chinese_check && chinese_folder_primary_failed(media, folder) {
        counts.check5 += 1;
        if counts.check5 <= 12 {
            eprintln!(
                "C5 folder={folder:?} file={file:?} title={title:?} titles={:?}",
                media
                    .titles
                    .iter()
                    .map(|t| (&t.text, &t.origin))
                    .collect::<Vec<_>>()
            );
        }
    }
    if dangling_fragment(title, folder) {
        counts.check6 += 1;
        if counts.check6 <= 8 {
            eprintln!("C6 folder={folder:?} file={file:?} title={title:?}");
        }
    }
    let segs = folder_segments(folder);
    let movie_folder =
        folder_kind == FolderKind::Movie || segs.iter().any(|s| is_movie_category(s));
    let has_structured_number = matches!(
        &media.numbering,
        Numbering::Special { .. }
            | Numbering::Date { issue: Some(_), .. }
            | Numbering::MonthDay { issue: Some(_), .. }
    );
    // Images, documents and the like are unknown whatever their names say.
    let non_media = [".nfo", ".txt", ".jpg", ".png", ".pdf", ".torrent"]
        .iter()
        .any(|ext| file.to_lowercase().ends_with(ext));
    if !non_media
        && explicit_episode_marker(file)
        && !has_episode_number(media)
        && !has_structured_number
        && !matches!(media.kind, ParsedKind::Extra(_))
        && !movie_folder
    {
        counts.check8 += 1;
        if counts.check8 <= 8 {
            eprintln!(
                "C8 folder={folder:?} file={file:?} kind={:?} num={:?}",
                media.kind, media.numbering
            );
        }
    }
    if media.kind == ParsedKind::Movie {
        let series = segs.iter().any(|s| is_series_category(s));
        if series && !movie_folder {
            let normalized_file = test_normalize_fullwidth(file);
            let stem = split_ext(&normalized_file).0;
            static RE_YEAR: OnceLock<Regex> = OnceLock::new();
            let has_year = re_cell_inv(&RE_YEAR, r"(?:19|20)\d{2}").is_match(stem);
            // One film (and its subtitle) under a category that holds both
            // films and series.
            let lone_film = folder_file_count <= 3
                && segs.iter().any(|s| {
                    ["纪录片", "记录片", "documentary", "documentaries", "动画"]
                        .iter()
                        .any(|c| s.eq_ignore_ascii_case(c))
                });
            let allowed = lone_film
                || stem_says_movie(file)
                || (has_year && title_differs_from_folder(folder, media))
                || has_date_like_code(test_normalize_fullwidth(file).as_str());
            if !allowed {
                counts.check9 += 1;
                if counts.check9 <= 8 {
                    eprintln!(
                        "C9 folder={folder:?} file={file:?} title={title:?} year={:?}",
                        media.year
                    );
                }
            }
        }
    }
    if !episode_continuity_ok(file, media) {
        counts.check10 += 1;
        if counts.check10 <= 8 {
            eprintln!(
                "C10 folder={folder:?} file={file:?} num={:?}",
                media.numbering
            );
        }
    }
    if !numbering_numbers_present(file, media)
        && !number_from_folder_code(folder, media)
        && !roman_part_number(file, media)
    {
        counts.check11 += 1;
        if counts.check11 <= 8 {
            eprintln!(
                "C11 folder={folder:?} file={file:?} num={:?}",
                media.numbering
            );
        }
    }
    if marker_title_should_have_fallback(folder, media) {
        counts.check12 += 1;
        if counts.check12 <= 8 {
            eprintln!("C12 folder={folder:?} file={file:?} title={title:?}");
        }
    }
}

#[derive(Debug, Clone)]
struct Case {
    folder: String,
    kind: FolderKind,
    files: Vec<String>,
}

fn case_looks_like_collection(case: &Case) -> bool {
    let refs: Vec<&str> = case.files.iter().map(|s| s.as_str()).collect();
    let parsed = parse_folder(&case.folder, &refs, case.kind);
    let mut keys: Vec<String> = Vec::new();
    for media in &parsed {
        if !matches!(media.kind, ParsedKind::Movie | ParsedKind::Episode) {
            continue;
        }
        if let Some(t) = media
            .titles
            .iter()
            .find(|t| matches!(t.origin, TitleOrigin::File))
        {
            let key = title_norm(&t.text);
            if !key.is_empty() && !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys.len() >= 2 && case.files.len() >= 2
}

fn parse_fixture(path: &Path) -> Vec<Case> {
    let text = fs::read_to_string(path).unwrap();
    let mut cases = Vec::new();
    let mut current: Option<Case> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("@kind") {
            if let Some(c) = current.as_mut() {
                c.kind = match rest.trim().to_ascii_lowercase().as_str() {
                    "movie" => FolderKind::Movie,
                    "show" => FolderKind::Show,
                    _ => FolderKind::Auto,
                };
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("@folder") {
            if let Some(c) = current.take() {
                cases.push(c);
            }
            current = Some(Case {
                folder: rest.trim().to_owned(),
                kind: FolderKind::Auto,
                files: Vec::new(),
            });
            continue;
        }
        if let Some(c) = current.as_mut() {
            let name = line.split('\t').next().unwrap_or(line).trim().to_owned();
            if !name.is_empty() {
                c.files.push(name);
            }
        }
    }
    if let Some(c) = current.take() {
        cases.push(c);
    }
    cases.retain(|c| !c.files.is_empty());
    cases
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(pos) if pos > 0 => (&name[..pos], &name[pos..]),
        _ => (name, ""),
    }
}

fn mutate_sep(name: &str) -> String {
    let (stem, ext) = split_ext(name);
    if stem.contains("www.") || stem.contains("http") {
        return name.to_owned();
    }
    let chars: Vec<char> = stem.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == ' ' && i + 2 < chars.len() && chars[i + 1] == '-' && chars[i + 2] == ' ' {
            out.push('.');
            i += 3;
            continue;
        }
        if c == '.' {
            let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
            let next_digit = i + 1 < chars.len() && chars[i + 1].is_ascii_digit();
            if prev_digit && next_digit {
                out.push('.');
            } else {
                out.push('_');
            }
        } else if c == '_' {
            out.push('.');
        } else {
            out.push(c);
        }
        i += 1;
    }
    format!("{out}{ext}")
}

fn mutate_append(name: &str, suffix: &str) -> String {
    let (stem, ext) = split_ext(name);
    format!("{stem}{suffix}{ext}")
}

fn mutate_fullwidth(name: &str) -> String {
    let (stem, ext) = split_ext(name);
    let mut out = String::new();
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(char::from_u32(c as u32 + 0xFEE0).unwrap());
        } else {
            out.push(c);
        }
    }
    format!("{out}{ext}")
}

fn mutate_lower(name: &str) -> String {
    name.to_ascii_lowercase()
}

fn mutate_tag_swap(name: &str) -> String {
    static TAG: OnceLock<Regex> = OnceLock::new();
    let re = re_cell_inv(
        &TAG,
        r"(?i)(?:2160p|1080p|1080i|720p|480p|4K|UHD|WEB-?DL|WEBRip|Blu-?Ray|BDRip|REMUX|HDTV|x264|x265|H\.?264|H\.?265|HEVC|FLAC|AAC|DDP|DTS|Atmos|TrueHD|10bit)",
    );
    let matches: Vec<_> = re.find_iter(name).collect();
    if matches.len() < 2 {
        return name.to_owned();
    }
    let a = matches[0];
    let b = matches[1];
    if a.as_str().eq_ignore_ascii_case(b.as_str()) {
        let c = matches.get(2);
        let Some(c) = c else {
            return name.to_owned();
        };
        if a.as_str().eq_ignore_ascii_case(c.as_str()) {
            return name.to_owned();
        }
        return format!(
            "{}{}{}{}{}{}",
            &name[..a.start()],
            c.as_str(),
            &name[a.end()..c.start()],
            a.as_str(),
            &name[c.end()..],
            ""
        );
    }
    format!(
        "{}{}{}{}{}",
        &name[..a.start()],
        b.as_str(),
        &name[a.end()..b.start()],
        a.as_str(),
        &name[b.end()..]
    )
}

fn season_of(media: &ParsedMedia) -> Option<u32> {
    match &media.numbering {
        Numbering::Season { season, .. } => Some(*season),
        Numbering::Date { season, .. } => *season,
        _ => None,
    }
}

fn episodes_of(media: &ParsedMedia) -> Vec<u32> {
    match &media.numbering {
        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => episodes.clone(),
        _ => Vec::new(),
    }
}

fn numbering_identity(media: &ParsedMedia) -> (Option<u32>, Vec<u32>, Option<u32>, bool) {
    let special = match &media.numbering {
        Numbering::Special { number, .. } => *number,
        _ => None,
    };
    (
        season_of(media),
        episodes_of(media),
        special,
        media.final_season,
    )
}

#[test]
fn output_invariants() {
    let mut counts = Counts::default();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/naming");
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    paths.sort();

    let mut cases = Vec::new();
    for p in &paths {
        cases.extend(parse_fixture(p));
    }

    // Original fixtures.
    let case_collection: Vec<bool> = cases.iter().map(case_looks_like_collection).collect();
    for (case, &is_coll) in cases.iter().zip(case_collection.iter()) {
        let refs: Vec<&str> = case.files.iter().map(|s| s.as_str()).collect();
        let parsed = parse_folder(&case.folder, &refs, case.kind);
        for (file, media) in case.files.iter().zip(parsed.iter()) {
            check_one(
                &case.folder,
                file,
                media,
                is_coll,
                case.kind,
                case.files.len(),
                &mut counts,
            );
        }
    }

    // 20k generated combo folders.
    for combo in naming_support::generate_combo_cases(20_000) {
        let parsed = parse_folder(&combo.folder, &[combo.file.as_str()], FolderKind::Auto);
        check_one(
            &combo.folder,
            &combo.file,
            &parsed[0],
            false,
            FolderKind::Auto,
            1,
            &mut counts,
        );
    }

    // Mutated fixtures.
    let mutations: [(&str, fn(&str) -> String); 7] = [
        ("sep", mutate_sep),
        ("copy", |n| mutate_append(n, " (1)")),
        ("hd", |n| mutate_append(n, "_高清")),
        ("fullwidth", mutate_fullwidth),
        ("lower", mutate_lower),
        ("tagswap", mutate_tag_swap),
        ("wrap", |n| n.to_owned()),
    ];
    for (case_idx, case) in cases.iter().enumerate() {
        let refs: Vec<&str> = case.files.iter().map(|s| s.as_str()).collect();
        let original = parse_folder(&case.folder, &refs, case.kind);
        let is_coll = case_collection.get(case_idx).copied().unwrap_or(false);
        for (mname, mutator) in mutations {
            let folder = if mname == "wrap" {
                if case.folder.is_empty() {
                    "下载".to_owned()
                } else {
                    format!("下载/{}", case.folder)
                }
            } else {
                case.folder.clone()
            };
            let mutated: Vec<String> = case.files.iter().map(|f| mutator(f)).collect();
            if mname == "wrap" && folder == case.folder {
                continue;
            }
            if mname != "wrap" && mutated == case.files {
                continue;
            }
            let mrefs: Vec<&str> = mutated.iter().map(|s| s.as_str()).collect();
            let parsed = parse_folder(&folder, &mrefs, case.kind);
            for (idx, media) in parsed.iter().enumerate() {
                if mname != "wrap" && mutated[idx] == case.files[idx] {
                    continue;
                }
                counts.mutants += 1;
                check_one(
                    &folder,
                    &mutated[idx],
                    media,
                    is_coll,
                    case.kind,
                    mutated.len(),
                    &mut counts,
                );
                let orig = &original[idx];
                let title_changed = title_norm(first_title(orig)) != title_norm(first_title(media))
                    && !(marker_only_title(first_title(orig))
                        && marker_only_title(first_title(media)));
                let numbering_changed = numbering_identity(orig) != numbering_identity(media);
                if title_changed || numbering_changed {
                    counts.check7 += 1;
                    if counts.check7 <= 15 {
                        eprintln!("C7 {mname} folder={folder:?} file={:?} -> {:?} orig_title={:?} new_title={:?} orig_num={:?} new_num={:?}", case.files[idx], mutated[idx], first_title(orig), first_title(media), orig.numbering, media.numbering);
                    }
                }
            }
        }
    }

    eprintln!(
        "INVARIANTS files={} mutants={} check1={} check2={} check3={} check4={} check5={} check6={} check7={} check8={} check9={} check10={} check11={} check12={}",
        counts.files,
        counts.mutants,
        counts.check1,
        counts.check2,
        counts.check3,
        counts.check4,
        counts.check5,
        counts.check6,
        counts.check7,
        counts.check8,
        counts.check9,
        counts.check10,
        counts.check11,
        counts.check12
    );
    assert_eq!(counts.check1, 0, "check1 unbalanced/broken title brackets");
    assert_eq!(counts.check2, 0, "check2 role-word-only title");
    assert_eq!(counts.check3, 0, "check3 partial episode number");
    assert_eq!(counts.check4, 0, "check4 numbering marker left in title");
    assert_eq!(counts.check5, 0, "check5 Chinese folder title not primary");
    assert_eq!(counts.check6, 0, "check6 dangling title fragment");
    assert_eq!(
        counts.check7, 0,
        "check7 mutation changed title/season/episode"
    );
    assert_eq!(
        counts.check8, 0,
        "check8 explicit episode marker without episode number"
    );
    assert_eq!(
        counts.check9, 0,
        "check9 series-folder movie without rule-3 exception"
    );
    assert_eq!(
        counts.check10, 0,
        "check10 non-contiguous episodes that were not explicitly written"
    );
    assert_eq!(
        counts.check11, 0,
        "check11 numbering number not backed by a full filename digit run"
    );
    assert_eq!(
        counts.check12, 0,
        "check12 marker-only title instead of folder title"
    );
}

#[test]
fn loose_titles_keep_removed_year_or_tag_material_last() {
    let parsed = parse_folder(
        "电影/未整理",
        &["HDR.2018.1080p.WEB-DL.mkv"],
        FolderKind::Auto,
    );
    let media = &parsed[0];
    assert_eq!(media.titles.first().unwrap().text, "HDR");
    let last = media.titles.last().unwrap();
    assert_eq!(last.origin, TitleOrigin::Loose);
    assert!(last.text.contains("HDR"));
    assert!(last.text.contains("2018"));
    assert!(last.text.contains("1080p"));

    let parsed = parse_folder("电影", &["2003 A Reef Voyage.mkv"], FolderKind::Auto);
    let media = &parsed[0];
    assert_eq!(media.titles.first().unwrap().text, "A Reef Voyage");
    let last = media.titles.last().unwrap();
    assert_eq!(last.origin, TitleOrigin::Loose);
    assert_eq!(last.text, "2003 A Reef Voyage");
}

#[test]
fn folder_year_tag_is_a_year_and_full_form_stays_last() {
    let parsed = parse_folder(
        "TV/Quiet Harbor 1998",
        &["Quiet.Harbor.1998.S01E01.mkv"],
        FolderKind::Auto,
    );
    let media = &parsed[0];
    assert_eq!(media.titles.first().unwrap().text, "Quiet Harbor");
    assert_eq!(media.year, Some(1998));
    assert_eq!(media.titles.last().unwrap().text, "Quiet Harbor 1998");
}
