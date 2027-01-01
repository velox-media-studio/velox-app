use super::*;

fn is_device_or_backup_folder(name: &str) -> bool {
    let Some(first) = name.trim().chars().next() else {
        return false;
    };
    let first = first.to_ascii_lowercase();
    if !matches!(
        first,
        '手' | '相'
            | '备'
            | '导'
            | '下'
            | '照'
            | '录'
            | '视'
            | '家'
            | 'd'
            | 'c'
            | 'b'
            | 'i'
            | 'e'
            | 's'
            | 'r'
    ) {
        return false;
    }
    let lower: String = name
        .trim()
        .chars()
        .filter(|c| c.is_alphanumeric() && !c.is_ascii_digit())
        .flat_map(|c| c.to_lowercase())
        .collect();
    if lower.is_empty() {
        return false;
    }
    const TERMS: &[&str] = &[
        "手机相册",
        "手机",
        "相机",
        "相册",
        "备份",
        "导入",
        "导出",
        "下载",
        "照片",
        "相片",
        "录像",
        "视频",
        "家庭录像",
        "dcim",
        "album",
        "albums",
        "camera",
        "backup",
        "download",
        "downloads",
        "import",
        "export",
        "screenshot",
        "screenshots",
        "recording",
        "recordings",
    ];
    let mut rest = lower.as_str();
    let mut matched = false;
    while !rest.is_empty() {
        let Some(term) = TERMS
            .iter()
            .filter(|t| rest.starts_with(**t))
            .max_by_key(|t| t.len())
        else {
            return false;
        };
        rest = &rest[term.len()..];
        matched = true;
    }
    matched
}

fn is_all_marker_folder(name: &str) -> bool {
    let parts: Vec<&str> = name
        .split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '.' | '_' | '/' | '\\' | '[' | ']' | '(' | ')' | '【' | '】' | '（' | '）'
                )
        })
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() < 2 {
        return false;
    }
    let mut marker_count = 0usize;
    for part in &parts {
        let lower = part.trim_matches('-').to_ascii_lowercase();
        if lower.is_empty() {
            continue;
        }
        if lower.len() == 4
            && lower.chars().all(|c| c.is_ascii_digit())
            && lower.parse::<u32>().ok().is_some_and(is_year_number)
        {
            continue;
        }
        let marker = matches!(
            lower.as_str(),
            "hd" | "bd"
                | "fhd"
                | "uhd"
                | "web"
                | "dl"
                | "rip"
                | "high"
                | "quality"
                | "高码"
                | "高码率"
                | "高清"
                | "超清"
                | "蓝光"
                | "国语"
                | "粤语"
                | "中字"
                | "简中"
                | "繁中"
                | "双语"
                | "双字"
                | "国语中字"
                | "中英字幕"
                | "中英双字"
                | "简繁字幕"
                | "双语字幕"
                | "无水印"
                | "无水印版"
                | "修复"
                | "修复版"
                | "完整版"
                | "收藏版"
                | "合集"
                | "全集"
                | "complete"
                | "series"
                | "collection"
                | "1080"
                | "720"
                | "2160"
                | "480"
                | "576"
        ) || lower.chars().all(|c| c.is_ascii_digit())
            || lower.split_once('s').is_some_and(|(head, tail)| {
                !head.is_empty() && !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit())
            })
            || is_pure_release_or_season(&lower);
        if !marker {
            return false;
        }
        marker_count += 1;
    }
    marker_count >= 2
}

pub(crate) fn is_meaningless_folder(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return true;
    }
    let key = trimmed.to_ascii_lowercase();
    let key = key.trim();
    if is_device_or_backup_folder(trimmed) || is_all_marker_folder(trimmed) {
        return true;
    }
    if matches!(
        key,
        "电影"
            | "电视剧"
            | "剧集"
            | "动漫"
            | "动画"
            | "番剧"
            | "综艺"
            | "国漫"
            | "日漫"
            | "日番"
            | "新番"
            | "韩剧"
            | "日剧"
            | "美剧"
            | "英剧"
            | "国产剧"
            | "欧美剧"
            | "港台剧"
            | "海外剧"
            | "华语"
            | "日韩"
            | "纪录片"
            | "movies"
            | "movie"
            | "films"
            | "film"
            | "硬盘"
            | "tv"
            | "tv shows"
            | "tvshows"
            | "shows"
            | "show"
            | "series"
            | "anime"
            | "variety"
            | "documentary"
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
            | "新建文件夹"
            | "new folder"
            | "正片"
            | "国语"
            | "中字"
            | "1080p"
            | "2160p"
            | "4k"
            | "uhd"
            | "720p"
            | "480p"
            | "高清"
            | "超清"
            | "蓝光"
            | "bluray"
            | "dvd"
            | "原盘"
            | "更新"
            | "最新电影"
            | "web-dl"
            | "bdrip"
            | "remux"
            | "bd"
            | "iso"
            | "blu-ray"
            | "bdmv"
            | "stream"
            | "video_ts"
            | "certificate"
            | "extras"
            | "extra"
            | "bonus"
            | "bonus features"
            | "featurettes"
            | "featurette"
            | "trailers"
            | "trailer"
            | "sample"
            | "samples"
            | "花絮"
            | "预告"
            | "幕后"
            | "特典"
            | "花絮特典"
            | "特典映像"
            | "映像特典"
            | "特典影像"
            | "メイキング"
            | "making"
            | "making of"
            | "behind the scenes"
            | "behindthescenes"
            | "behind_the_scenes"
            | "behind the scene"
            | "deleted scenes"
            | "deleted scene"
            | "deleted_scenes"
            | "interviews"
            | "interview"
            | "scenes"
            | "scene"
            | "shorts"
            | "short"
            | "clips"
            | "clip"
            | "other"
            | "others"
            | "backdrops"
            | "backdrop"
            | "删减片段"
            | "删减"
            | "采访"
            | "片场"
            | "制作特辑"
            | "年份"
            | "slipcover"
            | "dcim"
            | "100apple"
            | "合集"
            | "喜剧合集"
            | "动画电影"
            | "剧场版"
            | "电影分享"
            | "片库"
            | "待看"
            | "未看"
            | "经典"
            | "老片"
            | "按字母"
            | "剧"
            | "sps"
            | "sp"
            | "cm"
            | "pv"
            | "menu"
            | "scans"
            | "scan"
            | "预告花絮"
            | "subs"
            | "subtitles"
    ) {
        return true;
    }
    if trimmed.len() == 4 && trimmed.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(y) = trimmed.parse::<u32>() {
            if is_year_number(y) {
                return true;
            }
        }
    }
    let meta_words = ["片名", "标题", "命名"];
    let plain_name = trimmed
        .chars()
        .all(|c| !c.is_ascii_punctuation() && !c.is_whitespace());
    if plain_name {
        if let Some(word) = meta_words.iter().find(|w| trimmed.contains(**w)) {
            let is_plain_title_id = trimmed == *word
                || trimmed.strip_prefix(word).is_some_and(|rest| {
                    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric())
                });
            if !is_plain_title_id {
                return true;
            }
        }
    }
    // Alphabetical range folders such as `A-M` or `N-Z`.
    if trimmed.len() == 3 {
        let b = trimmed.as_bytes();
        let a = b[0].to_ascii_uppercase();
        let z = b[2].to_ascii_uppercase();
        if a.is_ascii_uppercase() && b[1] == b'-' && z.is_ascii_uppercase() && a <= z {
            return true;
        }
    }
    false
}

pub(crate) fn is_pure_release_or_season(text: &str) -> bool {
    static RE_PURE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_PURE,
        r"(?i)^(?:season[ ._-]*\d{1,2}|s\d{1,2}|specials?|sp|\d{3,4}[pi]|[0-9]+(?:bit|fps)|h\.?26[45]|x26[45]|hevc|avc|av1|hdr10\+?|hdr|dv|dovi|hlg|web-?dl|webrip|bdrip|blu-?ray|remux|hdtv|ddp|aac|ac3|flac|dts.*|truehd|atmos)$",
    );
    re.is_match(text.trim())
}

pub(crate) struct FolderSegmentInfo {
    pub season: Option<FolderSeason>,
    pub titles: Vec<String>,
    pub loose_titles: Vec<String>,
    pub year: Option<u16>,
    pub edition: Option<String>,
    pub miniseries: bool,
    pub final_season: bool,
}

pub(crate) fn strip_final_season_marker(text: &str) -> (bool, String) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)(?:The[ ._-]+)?Final[ ._-]+(?:Season|Chapters)(?:$|[ ._-]+)|最终季|最終季|最终章|最終章",
    );
    if let Some(m) = re.find(text) {
        let prefix = &text[..m.start()];
        let prefix_has_title = prefix
            .chars()
            .any(|c| c.is_alphanumeric() || is_cjk_ideograph(c));
        if !prefix_has_title {
            return (true, text.to_owned());
        }
        let mut out = String::new();
        out.push_str(prefix);
        out.push(' ');
        out.push_str(&text[m.end()..]);
        (true, normalize_spaces(&out))
    } else {
        (false, text.to_owned())
    }
}

pub(crate) fn strip_miniseries_marker(text: &str) -> (bool, String) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)[\(\[（【]?\s*(?:Miniseries|迷你剧|Limited[ ._-]+Series)\s*[\)\]）】]?",
    );
    if let Some(m) = re.find(text) {
        let mut out = String::new();
        out.push_str(&text[..m.start()]);
        out.push(' ');
        out.push_str(&text[m.end()..]);
        (true, normalize_spaces(&out))
    } else {
        (false, text.to_owned())
    }
}

pub(crate) fn loose_title_candidates(region: &str) -> Vec<String> {
    let emoji_stripped = strip_emoji(region);
    let normalized = normalize_title_separators(&emoji_stripped);
    let flat = normalized.replace(
        [
            '(', ')', '（', '）', '[', ']', '【', '】', '「', '」', '『', '』', '《', '》',
        ],
        " ",
    );
    let compact = normalize_spaces(&flat);
    if compact.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for raw in split_script_groups(&compact) {
        let cleaned = normalize_spaces(&raw);
        let trimmed = trim_title_punct(&cleaned).trim().to_owned();
        if !trimmed.is_empty()
            && !out
                .iter()
                .any(|x: &String| lowercase_key(x) == lowercase_key(&trimmed))
        {
            out.push(trimmed);
        }
    }
    out
}

pub(crate) fn parse_folder_segment(segment: &str) -> FolderSegmentInfo {
    let normalized = normalize_fullwidth(segment);
    let (miniseries, mini_stripped) = strip_miniseries_marker(normalized.as_ref());
    let (final_season, final_stripped) = strip_final_season_marker(&mini_stripped);
    let segment_owned = final_stripped;
    let segment = segment_owned.as_str();
    let (season, text) = strip_folder_season(segment);
    if is_meaningless_folder(&text) {
        return FolderSegmentInfo {
            season,
            titles: Vec::new(),
            loose_titles: Vec::new(),
            year: None,
            edition: None,
            miniseries,
            final_season,
        };
    }
    let trimmed_extra = text.trim_end();
    let extra_prefix = ["花絮", "幕后", "特典", "预告花絮", "预告"]
        .iter()
        .find_map(|suffix| trimmed_extra.strip_suffix(suffix))
        .map(str::trim_end)
        .filter(|prefix| !prefix.is_empty());
    let text = if let Some(prefix) = extra_prefix {
        prefix.to_owned()
    } else {
        text
    };
    if is_meaningless_folder(&text) {
        return FolderSegmentInfo {
            season,
            titles: Vec::new(),
            loose_titles: Vec::new(),
            year: None,
            edition: None,
            miniseries,
            final_season,
        };
    }
    let stripped = strip_ids_and_edition(&text);
    let copy_stripped = strip_copy_markers(&stripped.work);
    let annotated = strip_annotations(copy_stripped.as_ref());
    let annotated = strip_folder_annotations(&annotated);
    let (after_groups, _) = strip_leading_groups(&annotated);
    let mut cut = find_release_start(&after_groups).unwrap_or(after_groups.len());
    if let Some(hit) = detect_numbering(&after_groups) {
        cut = cut.min(hit.start);
    }
    if let Some((_, s_start, _)) = crate::naming::numbering::detect_season_only(&after_groups) {
        cut = cut.min(s_start);
    }
    let title_region = &after_groups[..cut];
    let trimmed_start = title_region.trim_start();
    let starts_latin = trimmed_start
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic());
    let mixed_space_chunk = !title_region.contains('.')
        && title_region.chars().any(|c| c.is_whitespace())
        && contains_han(title_region)
        && title_region.chars().any(|c| c.is_ascii_alphabetic())
        && starts_latin;
    let extracted = if mixed_space_chunk {
        let stereo = strip_stereo_tags(title_region);
        let ye = extract_year(stereo.as_ref());
        let edition = detect_edition(stereo.as_ref());
        let titles = clean_candidate(&ye.remaining, true)
            .into_iter()
            .collect::<Vec<_>>();
        ExtractedTitles {
            titles,
            year: ye.year,
            edition,
        }
    } else {
        extract_titles_from_region(title_region)
    };
    let mut extracted = extracted;
    fn dangling_year_base(title: &str) -> bool {
        let t = title.trim().trim_end_matches([' ', '-', '_']);
        let lower = t.to_ascii_lowercase();
        t.ends_with('的')
            || t.ends_with('之')
            || lower.ends_with(" of")
            || lower == "of"
            || lower.ends_with(" the end")
            || lower == "the end"
    }
    if extracted.year.is_some() && extracted.titles.iter().any(|t| dangling_year_base(t)) {
        extracted.titles = split_title_candidates(title_region);
        extracted.year = None;
    }
    let titles: Vec<String> = extracted
        .titles
        .into_iter()
        .filter(|t| !is_meaningless_folder(t) && !is_pure_release_or_season(t))
        .collect();
    let loose_titles = loose_title_candidates(title_region)
        .into_iter()
        .filter(|t| !is_meaningless_folder(t) && !is_pure_release_or_season(t))
        .collect();
    let edition = stripped
        .edition_tag
        .or(extracted.edition)
        .or_else(|| detect_edition(segment));
    FolderSegmentInfo {
        season,
        titles,
        loose_titles,
        year: extracted.year,
        edition,
        miniseries,
        final_season,
    }
}

pub(crate) fn title_case_if_all_lower(text: &str) -> String {
    let mut has_ascii_letter = false;
    for c in text.chars() {
        if c.is_ascii_alphabetic() {
            has_ascii_letter = true;
            if c.is_ascii_uppercase() {
                return text.to_owned();
            }
        }
    }
    if !has_ascii_letter {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut new_word = true;
    for c in text.chars() {
        if c.is_ascii_alphabetic() {
            if new_word {
                out.push(c.to_ascii_uppercase());
                new_word = false;
            } else {
                out.push(c.to_ascii_lowercase());
            }
        } else {
            out.push(c);
            if c.is_whitespace() || matches!(c, '-' | '/' | '&' | ':' | '：' | '|' | '·') {
                new_word = true;
            } else if !c.is_ascii_digit() && !matches!(c, '\'' | '’') {
                new_word = false;
            }
        }
    }
    out
}

pub(crate) fn parsed_titles(titles: Vec<String>, origin: TitleOrigin) -> Vec<ParsedTitle> {
    titles
        .into_iter()
        .map(|text| {
            let script = classify_script(&text);
            ParsedTitle {
                text,
                script,
                origin: origin.clone(),
            }
        })
        .collect()
}

pub(crate) fn is_generic_filename_title(title: &str) -> bool {
    let key = title.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "movie" | "movies" | "film" | "video" | "mv" | "untitled" | "未命名" | "正片"
    )
}

pub(crate) fn fallback_display_name(stem: &str) -> String {
    let cleaned = normalize_spaces(&stem.replace(['.', '_'], " "));
    let cleaned = trim_title_punct(&cleaned).to_owned();
    if cleaned.is_empty() {
        "Unknown".to_owned()
    } else {
        cleaned
    }
}
