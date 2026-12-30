use super::*;

pub(super) fn is_technical_variation_token(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if lower.starts_with('v') && lower[1..].chars().all(|c| c.is_ascii_digit()) && lower.len() > 1 {
        return true;
    }
    if let Ok(v) = lower.parse::<u32>() {
        if is_technical_number(v) || is_year_number(v) {
            return false;
        }
    }
    if (lower.ends_with('p') || lower.ends_with('i'))
        && lower[..lower.len() - 1].chars().all(|c| c.is_ascii_digit())
        && lower.len() > 1
    {
        return true;
    }
    if matches!(
        lower.as_str(),
        "4k" | "uhd"
            | "hdr"
            | "hdr10"
            | "hdr10+"
            | "hdr10plus"
            | "dv"
            | "dovi"
            | "hlg"
            | "sdr"
            | "x264"
            | "x265"
            | "h264"
            | "h265"
            | "h.264"
            | "h.265"
            | "hevc"
            | "avc"
            | "av1"
            | "vc-1"
            | "10bit"
            | "10-bit"
            | "ma10p"
            | "hi10p"
            | "60fps"
            | "23.976"
            | "2audio"
            | "web-dl"
            | "webdl"
            | "webrip"
            | "bdrip"
            | "brrip"
            | "bluray"
            | "blu-ray"
            | "remux"
            | "hdtv"
            | "hdtvrip"
            | "dvdrip"
    ) {
        return true;
    }
    [
        "ddp", "aac", "ac3", "eac3", "dts", "flac", "atmos", "truehd", "lpcm", "pcm", "opus",
        "mp3", "dd+",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

pub(super) fn find_part_marker(work: &str) -> Option<(u32, bool, bool, usize, usize)> {
    if !(work.contains('上')
        || work.contains('中')
        || work.contains('下')
        || contains_ascii_ci(work, "cd")
        || contains_ascii_ci(work, "disc")
        || contains_ascii_ci(work, "part")
        || contains_ascii_ci(work, "pt"))
    {
        return None;
    }
    static RE_WORD: OnceLock<Regex> = OnceLock::new();
    static RE_CN_SUFFIX: OnceLock<Regex> = OnceLock::new();
    static RE_CN_SINGLE: OnceLock<Regex> = OnceLock::new();
    static RE_CN_PAREN: OnceLock<Regex> = OnceLock::new();

    let re_word = re_cell(
        &RE_WORD,
        r"(?i)(?:^|[^A-Za-z0-9])((?:CD|Disc|Part|Pt)[ ._-]?)(\d{1,2})(?:$|[^A-Za-z0-9])",
    );
    for cap in re_word.captures_iter(work) {
        let prefix = cap.get(1).unwrap();
        let num = cap.get(2).unwrap();
        if let Ok(value) = num.as_str().parse::<u32>() {
            let marker_start = prefix.start();
            let marker_end = num.end();
            let mut start = marker_start;
            // Include a preceding separator bracket/space in the removed range.
            while start > 0 {
                let prev = work[..start].chars().next_back().unwrap();
                if matches!(prev, '(' | '（' | '[' | '【' | ' ') {
                    start -= prev.len_utf8();
                } else {
                    break;
                }
            }
            return Some((value, false, false, start, marker_end));
        }
    }

    let re_cn_suffix = re_cell(&RE_CN_SUFFIX, r"(?P<ch>[上中下])(?:集|部|篇)");
    for cap in re_cn_suffix.captures_iter(work) {
        let ch = cap.name("ch").unwrap().as_str();
        let full = cap.get(0).unwrap();
        let before_ok = true;
        let after = &work[full.end()..];
        let after_ok = after
            .trim_start_matches([' ', '.', '_', '-', '[', '(', '【', '（'])
            .chars()
            .next()
            .is_none_or(|c| !(is_cjk_ideograph(c) && !matches!(c, '高' | '超')));
        if !before_ok || !after_ok {
            continue;
        }
        let value = match ch {
            "上" => (1, false, false),
            "中" => (2, true, false),
            _ => (2, false, true),
        };
        return Some((value.0, value.1, value.2, full.start(), full.end()));
    }

    let re_cn_paren = re_cell(&RE_CN_PAREN, r"[\(（]\s*([上中下])\s*[\)）]");
    if let Some(cap) = re_cn_paren.captures(work) {
        let ch = cap.get(1).unwrap().as_str();
        let full = cap.get(0).unwrap();
        let value = match ch {
            "上" => (1, false, false),
            "中" => (2, true, false),
            _ => (2, false, true),
        };
        return Some((value.0, value.1, value.2, full.start(), full.end()));
    }

    let re_cn_single = re_cell(
        &RE_CN_SINGLE,
        r"(?:^|[\s._\-期集话話0-9])([上中下])(?:$|[\s._\-\]\)）：:]|(?:_|\s)*(?:超清|高清))",
    );
    for cap in re_cn_single.captures_iter(work) {
        let ch = cap.get(1).unwrap();
        let full = cap.get(0).unwrap();
        let before = work[..ch.start()].chars().next_back();
        // Attached right after 期/集/话 is fine; otherwise require a separator.
        let sep_ok = before.is_none()
            || matches!(
                before,
                Some(' ' | '.' | '_' | '-' | '期' | '集' | '话' | '話')
            )
            || before.is_some_and(|c| c.is_ascii_digit());
        if !sep_ok {
            continue;
        }
        let after = &work[ch.end()..];
        let tail_ok = after.is_empty()
            || after.chars().next().is_some_and(|c| {
                c.is_whitespace()
                    || matches!(c, '.' | '_' | '-' | '）' | ')' | ']' | '【' | '：' | ':')
            })
            || after
                .trim_start_matches([' ', '.', '_', '-'])
                .starts_with("超清")
            || after
                .trim_start_matches([' ', '.', '_', '-'])
                .starts_with("高清");
        if !tail_ok {
            continue;
        }
        let value = match ch.as_str() {
            "上" => (1, false, false),
            "中" => (2, true, false),
            _ => (2, false, true),
        };
        let mut start = ch.start();
        let mut end = ch.end();
        if let Some(prev) = before {
            if prev == ' ' || prev == '.' || prev == '_' || prev == '-' {
                start -= prev.len_utf8();
            }
        }
        if after.starts_with('）') || after.starts_with(')') {
            end += after.chars().next().unwrap().len_utf8();
        }
        let _ = full;
        return Some((value.0, value.1, value.2, start, end));
    }
    None
}

pub(super) fn title_fold_key(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch == '&' {
            out.push_str("and");
        } else if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

pub(super) fn collection_title_key(s: &str) -> String {
    let key = title_fold_key(s);
    let trimmed = key
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .to_owned();
    if trimmed.is_empty() {
        key
    } else {
        trimmed
    }
}

pub(super) fn has_cjk(text: &str) -> bool {
    text.chars()
        .any(|c| crate::naming::tokens::is_cjk_ideograph(c) || crate::naming::tokens::is_kana(c))
}

pub(super) fn is_initials_of(short: &str, full: &str) -> bool {
    let s = short.trim();
    if s.is_empty() || s.len() > 3 || !s.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let initials: String = full
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .filter_map(|w| w.chars().next())
        .filter(|c| c.is_alphabetic())
        .flat_map(|c| c.to_lowercase())
        .collect();
    initials == s.to_ascii_lowercase()
}

pub(super) struct MergeFlags {
    pub(super) is_extra: bool,
    pub(super) folder_is_collection: bool,
    pub(super) file_has_year: bool,
    pub(super) preserve_file_case: bool,
}

pub(super) fn merge_titles(
    own_titles: &[String],
    folder_titles: &[ParsedTitle],
    flags: MergeFlags,
    loose_titles: &[String],
    folder_loose_titles: &[ParsedTitle],
) -> Vec<ParsedTitle> {
    let MergeFlags {
        is_extra,
        folder_is_collection,
        file_has_year,
        preserve_file_case,
    } = flags;
    if own_titles.is_empty() && folder_titles.is_empty() && loose_titles.is_empty() {
        return Vec::new();
    }
    let file_first = own_titles.first().map(|s| s.as_str()).unwrap_or("");
    let folder_first = folder_titles.first().map(|t| t.text.as_str()).unwrap_or("");
    let same = !file_first.is_empty()
        && !folder_first.is_empty()
        && title_fold_key(file_first) == title_fold_key(folder_first);
    let initial_abbr = is_initials_of(file_first, folder_first);
    let file_has_alpha = file_first.chars().any(|c| c.is_alphabetic());
    let file_key = title_fold_key(file_first);
    let folder_key = title_fold_key(folder_first);
    let folder_adds_year_digits = !file_key.is_empty()
        && folder_key.starts_with(&file_key)
        && folder_key.len() > file_key.len()
        && folder_key[file_key.len()..]
            .chars()
            .all(|c| c.is_ascii_digit());
    let prefer_file_spelling = same
        && file_first != folder_first
        && (file_first.contains('\'') || file_first.contains('’'));
    let folder_preferred = !folder_titles.is_empty()
        && !folder_is_collection
        && (own_titles.is_empty()
            || is_extra
            || initial_abbr
            || folder_adds_year_digits
            || (same && !file_has_year && !prefer_file_spelling)
            || (file_has_alpha && !file_has_year && !has_cjk(file_first) && has_cjk(folder_first)));

    let mut out: Vec<ParsedTitle> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let push =
        |text: String, origin: TitleOrigin, out: &mut Vec<ParsedTitle>, seen: &mut Vec<String>| {
            let text = if matches!(origin, TitleOrigin::Loose)
                || (preserve_file_case && matches!(origin, TitleOrigin::File))
            {
                text
            } else {
                title_case_if_all_lower(&text)
            };
            let key = title_fold_key(&text);
            if key.is_empty() || seen.contains(&key) {
                return;
            }
            seen.push(key);
            out.push(ParsedTitle {
                script: crate::naming::tokens::classify_script(&text),
                text,
                origin,
            });
        };
    if folder_preferred {
        for ft in folder_titles {
            push(ft.text.clone(), ft.origin.clone(), &mut out, &mut seen);
        }
        for t in own_titles {
            push(t.clone(), TitleOrigin::File, &mut out, &mut seen);
        }
    } else {
        for t in own_titles {
            push(t.clone(), TitleOrigin::File, &mut out, &mut seen);
        }
        for ft in folder_titles {
            push(ft.text.clone(), ft.origin.clone(), &mut out, &mut seen);
        }
    }
    for t in loose_titles {
        push(t.clone(), TitleOrigin::Loose, &mut out, &mut seen);
    }
    for ft in folder_loose_titles {
        push(ft.text.clone(), TitleOrigin::Loose, &mut out, &mut seen);
    }
    out
}

pub(super) fn trim_weak_tail(stem: &str) -> usize {
    static RE_TAIL_BRACKET: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_TAIL_BRACKET,
        r"(?i)\s*[\[【(（][^\]】)）]*(?:720P|1080P|1080I|2160P|4K|UHD|HDR|HEVC|AVC|X264|X265|H\.?264|H\.?265|FLAC|AAC|DDP|DTS|WEB|BD|END|FIN|COMPLETE|完|合集|全集|字幕|中字|简中|簡中|繁体|CHS|CHT)[^\]】)）]*[\]】)）]\s*$",
    );
    let mut end = stem.len();
    for _ in 0..4 {
        let Some(m) = re.find(&stem[..end]) else {
            break;
        };
        end = m.start();
    }
    end
}

pub(super) fn year_is_title_phrase(title_region: &str, year: u16) -> bool {
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_YEAR, r"(?:19|20)\d{2}");
    let mut last_pos = None;
    for m in re.find_iter(title_region) {
        if m.as_str().parse::<u16>().ok() == Some(year) {
            last_pos = Some(m.start());
        }
    }
    let Some(pos) = last_pos else {
        return false;
    };
    let before = &title_region[..pos];
    let cleaned = before.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, '.' | '_' | '-' | '(' | '（' | '[' | '【' | '·')
    });
    if cleaned.ends_with('年') {
        return true;
    }
    let last_word: String = cleaned
        .chars()
        .rev()
        .take_while(|c| c.is_alphabetic())
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>()
        .to_lowercase();
    matches!(
        last_word.as_str(),
        "of" | "in" | "the" | "to" | "from" | "at" | "on"
    )
}

pub(super) fn file_says_movie(stem: &str) -> bool {
    if stem.contains("剧场版") || stem.contains("电影版") {
        return true;
    }
    static RE_MOVIE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_MOVIE, r"(?i)(?:^|[^A-Za-z0-9])movie(?:$|[^A-Za-z0-9])");
    re.is_match(stem)
}

pub(super) fn first_year_in(text: &str) -> Option<u16> {
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_YEAR, r"(?:19|20)\d{2}");
    for m in re.find_iter(text) {
        if let Ok(y) = m.as_str().parse::<u16>() {
            let (start, end) = (m.start(), m.end());
            let before_digit = start > 0
                && text
                    .as_bytes()
                    .get(start - 1)
                    .is_some_and(|b| b.is_ascii_digit());
            let after_digit = text.as_bytes().get(end).is_some_and(|b| b.is_ascii_digit());
            if !before_digit && !after_digit && is_year_number(y as u32) {
                return Some(y);
            }
        }
    }
    None
}

pub(super) fn has_date_like_digits(stem: &str) -> bool {
    let bytes = stem.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let len = i - start;
            if len == 6 || len == 8 {
                return true;
            }
            if len == 4 {
                if let Ok(y) = stem[start..i].parse::<u32>() {
                    if is_year_number(y) {
                        return true;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    false
}

pub(super) fn re_bracket_tail(text: &str) -> Option<usize> {
    let trimmed = text.trim_end();
    if let Some(close) = trimmed.chars().next_back() {
        let open = match close {
            ']' => '[',
            ')' => '(',
            '】' => '【',
            '）' => '（',
            _ => return None,
        };
        if let Some(pos) = trimmed[..trimmed.len() - close.len_utf8()].rfind(open) {
            return Some(trimmed[..pos].trim_end().len());
        }
    }
    None
}

pub(super) fn find_weak_trailing_number(stem: &str) -> Option<(Vec<u32>, usize, usize)> {
    static RE_PAREN: OnceLock<Regex> = OnceLock::new();
    static RE_DASH: OnceLock<Regex> = OnceLock::new();
    static RE_SPACE: OnceLock<Regex> = OnceLock::new();
    static RE_DOT: OnceLock<Regex> = OnceLock::new();
    static RE_UNDERSCORE: OnceLock<Regex> = OnceLock::new();
    let checks: [(&str, &'static OnceLock<Regex>); 5] = [
        ("paren", &RE_PAREN),
        ("dot", &RE_DOT),
        ("underscore", &RE_UNDERSCORE),
        ("dash", &RE_DASH),
        ("space", &RE_SPACE),
    ];
    let patterns = [
        r"^(.*?)[（(](\d{1,4})(?:[-~](\d{1,4}))?(?:v\d+)?[）)]$",
        r"^(.*?)\.(\d{1,4})(?:[-~](\d{1,4}))?(?:v\d+)?$",
        r"^(.*?)_(\d{1,4})(?:[-~](\d{1,4}))?(?:v\d+)?$",
        r"^(.*?)[ \t]*[-–—][ \t]*(\d{1,4})(?:[-~](\d{1,4}))?(?:v\d+)?$",
        r"^(.*?)[ \t]+(\d{1,4})(?:[-~](\d{1,4}))?(?:v\d+)?$",
    ];
    static RE_CN_TAIL: OnceLock<Regex> = OnceLock::new();
    let cn_tail_re = re_cell(
        &RE_CN_TAIL,
        r"(?i)(?:[\s._-]+(?:国语中字|国英双语中字|中英字幕|中文字幕|HDR10\+?|HDR|HLG|DOVI|DV|4K|UHD|2160p|1080p|1080i|720p|576p|480p|WEB-?DL|WEBRip|Blu-?Ray|REMUX|HDTV|BD|x264|x265|H\.?26[45]|HEVC|AVC|AAC|FLAC|DTS|DDP|中字|简中|繁中|高码率|高清|超清|END|FIN|COMPLETE|完|抢先版|先导片|正片|加更版|纯享版|更新中|国语|双语|简繁))+\s*$",
    );
    let mut tail_end = trim_weak_tail(stem);
    for _ in 0..3 {
        let chunk = &stem[..tail_end];
        if let Some(m) = cn_tail_re.find(chunk) {
            tail_end = m.start();
        } else {
            break;
        }
    }
    if let Some(rel) = find_release_start(&stem[..tail_end]) {
        tail_end = rel;
    }
    loop {
        let mut plain_end = tail_end;
        while plain_end > 0 {
            let prev = stem[..plain_end].chars().next_back().unwrap();
            if prev.is_whitespace() || matches!(prev, '.' | '_' | '[' | '(' | '（' | '【') {
                plain_end -= prev.len_utf8();
            } else {
                break;
            }
        }
        if plain_end == tail_end {
            break;
        }
        tail_end = plain_end;
        if let Some(m) = re_bracket_tail(&stem[..tail_end]) {
            tail_end = m;
        }
    }
    let stem = &stem[..tail_end];
    for ((_, cell), pat) in checks.into_iter().zip(patterns) {
        let re = re_cell(cell, pat);
        if let Some(cap) = re.captures(stem) {
            let title = cap.get(1).unwrap().as_str();
            let num = cap.get(2).unwrap();
            if !title.chars().any(|c| c.is_alphanumeric()) {
                continue;
            }
            let value = num.as_str().parse::<u32>().ok()?;
            if value == 0 || is_year_number(value) || is_technical_number(value) {
                continue;
            }
            let mut episodes = vec![value];
            if let Some(second) = cap.get(3) {
                if let Ok(last) = second.as_str().parse::<u32>() {
                    if last != value && !is_year_number(last) && !is_technical_number(last) {
                        if last > value && last - value <= 500 {
                            for n in (value + 1)..=last {
                                episodes.push(n);
                            }
                        } else {
                            episodes.push(last);
                        }
                    }
                }
            }
            let marker_start = num.start();
            // Include the separator before the number in the cut range.
            let mut start = marker_start;
            while start > 0 {
                let prev = stem[..start].chars().next_back().unwrap();
                if matches!(prev, ' ' | '\t' | '-' | '–' | '—' | '（' | '(' | '.' | '_') {
                    start -= prev.len_utf8();
                } else {
                    break;
                }
            }
            let base_end = cap.get(3).map(|m| m.end()).unwrap_or(num.end());
            let end = if stem[base_end..].starts_with('）') || stem[base_end..].starts_with(')') {
                base_end + 1
            } else {
                base_end
            };
            return Some((episodes, start, end));
        }
    }
    None
}

pub(super) fn prepare_stem_for_weak(file: &str) -> String {
    let raw = file_stem(file);
    let no_emoji = strip_emoji(raw);
    let normalized = normalize_fullwidth(&no_emoji).into_owned();
    static RE_COPY_SUFFIX: OnceLock<Regex> = OnceLock::new();
    let copy_re = re_cell(&RE_COPY_SUFFIX, r"(?:\s+\(\s*\d{1,3}\s*\))+\s*$");
    let without_copy = copy_re.replace(&normalized, "").into_owned();
    let without_copy = strip_copy_markers(&without_copy).into_owned();
    let (without_copy, _) = strip_leading_groups(&without_copy);
    if let Some((_, _, _, start, end)) = find_part_marker(&without_copy) {
        let mut rebuilt = String::new();
        rebuilt.push_str(&without_copy[..start]);
        rebuilt.push(' ');
        rebuilt.push_str(&without_copy[end..]);
        rebuilt.trim().to_owned()
    } else {
        without_copy.trim().to_owned()
    }
}

pub(super) fn attached_title_number(stem: &str) -> Option<(String, String, u32, usize, usize)> {
    let bytes = stem.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let len = i - start;
        if len == 0 || len > 3 || start == 0 {
            continue;
        }
        let prefix = &stem[..start];
        let Some(last) = prefix.chars().next_back() else {
            continue;
        };
        if !last.is_alphabetic() || last.is_ascii_digit() {
            continue;
        }
        // Do not read codec tags such as x264/h265 as an attached number.
        if matches!(last, 'x' | 'X' | 'h' | 'H')
            && stem[start..i]
                .parse::<u32>()
                .ok()
                .is_some_and(|v| (200..=270).contains(&v))
        {
            continue;
        }
        if !prefix
            .chars()
            .any(|c| c.is_alphabetic() || is_cjk_ideograph(c))
        {
            continue;
        }
        if let Some(c) = stem[i..].chars().next() {
            if c.is_ascii_alphanumeric()
                || is_cjk_ideograph(c)
                || crate::naming::tokens::is_kana(c)
                || crate::naming::tokens::is_hangul(c)
            {
                continue;
            }
        }
        let digits = &stem[start..i];
        let Ok(value) = digits.parse::<u32>() else {
            continue;
        };
        if value == 0 || is_year_number(value) || is_technical_number(value) {
            continue;
        }
        return Some((prefix.to_owned(), digits.to_owned(), value, start, i));
    }
    None
}

pub(super) fn folder_title_attached(
    work: &str,
    folder_titles: &[ParsedTitle],
) -> Option<(String, String, u32, usize, usize)> {
    for ft in folder_titles {
        let title = ft.text.trim();
        if title.is_empty() {
            continue;
        }
        let n = title.len();
        if work.len() <= n || !work.is_char_boundary(n) {
            continue;
        }
        if !work[..n].eq_ignore_ascii_case(title) {
            continue;
        }
        let rest = &work[n..];
        let mut digits_end = 0usize;
        for c in rest.chars() {
            if c.is_ascii_digit() {
                digits_end += c.len_utf8();
            } else {
                break;
            }
        }
        if digits_end == 0 || digits_end > 3 {
            continue;
        }
        let digits = &rest[..digits_end];
        if let Some(c) = rest[digits_end..].chars().next() {
            if c.is_ascii_alphanumeric()
                || is_cjk_ideograph(c)
                || crate::naming::tokens::is_kana(c)
                || crate::naming::tokens::is_hangul(c)
            {
                continue;
            }
        }
        let Ok(value) = digits.parse::<u32>() else {
            continue;
        };
        if value == 0 || is_year_number(value) || is_technical_number(value) {
            continue;
        }
        return Some((
            title.to_owned(),
            digits.to_owned(),
            value,
            n,
            n + digits_end,
        ));
    }
    None
}

pub(super) fn folder_category_lower(seg: &str) -> String {
    seg.trim().to_ascii_lowercase()
}

pub(super) fn is_movie_category(seg: &str) -> bool {
    let key = folder_category_lower(seg);
    matches!(
        key.as_str(),
        "电影"
            | "movies"
            | "movie"
            | "films"
            | "film"
            | "片库"
            | "待看"
            | "未看"
            | "电影分享"
            | "动画电影"
            | "单片"
    ) || key.contains("电影")
}

pub(super) fn is_series_category(seg: &str) -> bool {
    let key = folder_category_lower(seg);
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
            | "港剧"
            | "台剧"
            | "泰剧"
            | "日韩剧"
            | "韩日剧"
            | "日韩"
            | "国产"
            | "欧美"
    )
}

pub(super) fn is_disc_classification(seg: &str) -> bool {
    let key = seg.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "bd" | "dvd"
            | "uhd"
            | "iso"
            | "remux"
            | "bluray"
            | "blu-ray"
            | "蓝光"
            | "原盘"
            | "高清"
            | "超清"
            | "4k"
            | "1080p"
            | "2160p"
            | "bdmv"
            | "video_ts"
            | "stream"
    )
}

pub(super) fn is_person_collection_folder(seg: &str) -> bool {
    let key = seg.trim().to_ascii_lowercase();
    key.contains("导演")
        || key.contains("導演")
        || key.contains("演员")
        || key.contains("演員")
        || key.contains("影人")
        || key.contains("director")
        || key.contains("actor")
        || key.contains("filmmaker")
        || key.contains("作品集")
}

pub(super) fn is_year_sort_marker(seg: &str) -> bool {
    let key = seg.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "按年份" | "年份" | "年代" | "按年代" | "by year" | "byyear" | "years" | "year"
    )
}

pub(super) fn qualified_year_dir(segments: &[&str]) -> Option<u16> {
    let mut found = None;
    for (i, seg) in segments.iter().enumerate() {
        let t = seg.trim();
        if t.len() != 4 || !t.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(y) = t.parse::<u16>() else {
            continue;
        };
        if !is_year_number(y as u32) {
            continue;
        }
        let qualified = i > 0
            && segments
                .get(i - 1)
                .is_some_and(|parent| is_year_sort_marker(parent) || is_movie_category(parent));
        if qualified {
            found = Some(y);
        }
    }
    found
}

pub(super) fn strip_trailing_language_completion(work: &str) -> std::borrow::Cow<'_, str> {
    const LANGUAGE_TAGS: [&str; 16] = [
        "韩语中字",
        "韩语字幕",
        "国语配音",
        "国语中字",
        "粤语配音",
        "粤语中字",
        "中英字幕",
        "中文字幕",
        "双语中字",
        "简体中字",
        "繁体中字",
        "国语",
        "粤语",
        "韩语",
        "双语",
        "中字",
    ];
    const COMPLETION_TAGS: [&str; 4] = ["完结", "END", "FIN", "完"];
    let trimmed = work.trim_end();
    let last = trimmed.chars().next_back();
    if !matches!(
        last,
        Some('字' | '幕' | '音' | '语' | '文' | '完' | 'D' | 'd' | 'N' | 'n')
    ) {
        return std::borrow::Cow::Borrowed(trimmed);
    }
    let maybe_lang = LANGUAGE_TAGS.iter().any(|tag| trimmed.ends_with(tag));
    let maybe_completion = trimmed.ends_with("完") || trimmed.ends_with("完结") || {
        let bytes = trimmed.as_bytes();
        bytes.len() >= 3
            && (bytes[bytes.len() - 3..].eq_ignore_ascii_case(b"END")
                || bytes[bytes.len() - 3..].eq_ignore_ascii_case(b"FIN"))
    };
    if !maybe_lang && !maybe_completion {
        return std::borrow::Cow::Borrowed(trimmed);
    }
    let mut current = trimmed.to_owned();
    let mut any_changed = false;
    loop {
        let mut changed = false;
        for tag in LANGUAGE_TAGS {
            if let Some(prefix) = current.strip_suffix(tag) {
                if !prefix.trim().is_empty() {
                    current = prefix.trim_end().to_owned();
                    changed = true;
                    any_changed = true;
                    break;
                }
            }
        }
        if changed {
            continue;
        }
        for tag in COMPLETION_TAGS {
            let matches_suffix = if tag.is_ascii() {
                let bytes = current.as_bytes();
                bytes.len() >= tag.len()
                    && bytes[bytes.len() - tag.len()..].eq_ignore_ascii_case(tag.as_bytes())
            } else {
                current.ends_with(tag)
            };
            if !matches_suffix {
                continue;
            }
            let prefix = &current[..current.len() - tag.len()];
            let trimmed_prefix = prefix.trim_end_matches([' ', '.', '_', '-']);
            if trimmed_prefix
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_digit())
            {
                current = trimmed_prefix.to_owned();
                changed = true;
                any_changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    if any_changed {
        std::borrow::Cow::Owned(current)
    } else {
        std::borrow::Cow::Borrowed(trimmed)
    }
}

pub(super) fn convert_bu_season(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"第\s*([0-9零〇一二两三四五六七八九十百]+)\s*部");
    re.replace_all(text, "第$1季").into_owned()
}

pub(super) fn convert_ordinal_season(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)(?:^|[^A-Za-z0-9])(\d{1,2})(?:st|nd|rd|th)[ ._-]+Season",
    );
    let mut out = String::new();
    let mut cursor = 0;
    for cap in re.captures_iter(text) {
        let num = cap.get(1).unwrap();
        let full = cap.get(0).unwrap();
        let prefix_len = full.as_str().len()
            - full
                .as_str()
                .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
                .len();
        let keep_prefix = &full.as_str()[..prefix_len];
        out.push_str(&text[cursor..full.start()]);
        out.push_str(keep_prefix);
        out.push_str("Season ");
        out.push_str(num.as_str());
        cursor = full.end();
    }
    out.push_str(&text[cursor..]);
    out
}

pub(super) fn trailing_wrapped_year(seg: &str) -> Option<u16> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"[\(（\[【]\s*((?:19|20)\d{2})\s*[\)）\]】]\s*$");
    let cap = re.captures(seg.trim())?;
    cap.get(1)?.as_str().parse::<u16>().ok()
}

pub(super) fn extract_whole_season_collection(text: &str) -> (Option<u32>, String) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"(?:全|共)\s*(\d{1,2})\s*[话話集期]\s*(?:合集|全集)");
    if let Some(cap) = re.captures(text) {
        if let Some(n) = cap.get(1).and_then(|m| m.as_str().parse::<u32>().ok()) {
            if (1..=60).contains(&n) {
                let full = cap.get(0).unwrap();
                let mut out = String::new();
                out.push_str(&text[..full.start()]);
                out.push(' ');
                out.push_str(&text[full.end()..]);
                return (Some(n), out);
            }
        }
    }
    (None, text.to_owned())
}

pub(super) fn leading_serial_parts(text: &str) -> Option<(u32, usize)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"^(\d{1,3})[.\-_ ]+(.+)$");
    let cap = re.captures(text)?;
    let index = cap.get(1)?.as_str().parse::<u32>().ok()?;
    let rest = cap.get(2)?.as_str();
    if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let base = cap.get(0)?.as_str();
    let dig_len = cap.get(1)?.as_str().len();
    let mut end = dig_len;
    for ch in base[dig_len..].chars() {
        if matches!(ch, '.' | '-' | '_' | ' ') {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    Some((index, end))
}

pub(super) fn has_direct_cjk_episode(file: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE, r"第\s*[0-9零〇一二两三四五六七八九十百]+\s*[集话話回]");
    let raw = file_stem(file);
    let no_emoji = strip_emoji(raw);
    let normalized = normalize_fullwidth(&no_emoji);
    let stem = normalized.as_ref();
    for m in re.find_iter(stem) {
        let next = stem[m.end()..].chars().next();
        if next.is_some_and(|c| {
            is_cjk_ideograph(c) && !matches!(c, '大' | '完' | '终' | '終' | '上' | '中' | '下')
        }) {
            return true;
        }
    }
    false
}

pub(super) fn trim_trailing_noise_for_extra(text: &str) -> &str {
    let mut out = text.trim_end();
    loop {
        let before = out;
        for suffix in [
            "_高清",
            "_超清",
            "_中字",
            "_国语中字",
            "_简中",
            "_繁中",
            "_高码率",
            " 高清",
            ".高清",
            "-高清",
        ] {
            if let Some(stripped) = out.strip_suffix(suffix) {
                out = stripped.trim_end();
                break;
            }
        }
        if out == before {
            return out;
        }
    }
}

pub(super) fn clean_trailing_suffixes(input: &str) -> Cow<'_, str> {
    let maybe_noise = input.ends_with(')')
        || input.ends_with('）')
        || input.ends_with("高清")
        || input.ends_with("超清")
        || input.ends_with("中字")
        || input.ends_with("简中")
        || input.ends_with("繁中")
        || input.ends_with("码率");
    if !maybe_noise {
        return Cow::Borrowed(input);
    }
    static RE_COPY: OnceLock<Regex> = OnceLock::new();
    let copy_re = re_cell(&RE_COPY, r"(?:\s+\(\s*\d{1,3}\s*\))+\s*$");
    let mut current = input.to_owned();
    let mut changed = false;
    loop {
        let trimmed_noise = trim_trailing_noise_for_extra(&current);
        if trimmed_noise.len() != current.len() {
            current = trimmed_noise.to_owned();
            changed = true;
            continue;
        }
        if current.contains('(') {
            let replaced = copy_re.replace(&current, "");
            if replaced.len() != current.len() {
                current = replaced.into_owned();
                changed = true;
                continue;
            }
        }
        break;
    }
    if changed {
        Cow::Owned(current)
    } else {
        Cow::Borrowed(input)
    }
}

pub(super) fn file_stem(file: &str) -> &str {
    // `file_names` are bare file names from one folder. Slashes inside the
    // string are multilingual title separators, not directory separators.
    match file.rfind('.') {
        Some(0) => "",
        Some(pos) if pos > 0 => &file[..pos],
        _ => file,
    }
}

pub(super) fn find_collection_index_candidate(stem: &str) -> Option<(u32, usize, usize)> {
    let bytes = stem.as_bytes();
    let mut digits = 0;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() && digits < 4 {
        digits += 1;
    }
    if digits == 0 || digits > 3 {
        return None;
    }
    let digits_str = &stem[..digits];
    let value = digits_str.parse::<u32>().ok()?;
    if value == 0 || matches!(value, 9 | 24 | 30 | 86 | 100 | 300) {
        return None;
    }
    let mut end = digits;
    let mut saw_sep = false;
    while end < bytes.len() && matches!(bytes[end], b' ' | b'.' | b'_' | b'-' | b'\t') {
        end += 1;
        saw_sep = true;
    }
    if !saw_sep || end >= bytes.len() {
        return None;
    }
    let rest = &stem[end..];
    static YEAR: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&YEAR, r"(?:19|20)\d{2}");
    let year_match = re.find(rest)?;
    let before_year = &rest[..year_match.start()];
    if !before_year
        .chars()
        .any(|c| c.is_alphabetic() || c.is_ascii_alphanumeric() && !c.is_ascii_digit())
    {
        return None;
    }
    Some((value, 0, end))
}

pub(super) fn collection_index_end(stem: &str) -> Option<usize> {
    find_collection_index_candidate(stem).map(|(_, _, end)| end)
}
