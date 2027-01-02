use super::*;
use std::sync::OnceLock;

use regex::Regex;

pub(crate) fn tail_has_non_year_text(tail: &str) -> bool {
    let bytes = tail.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start == 4 {
                if let Ok(v) = tail[start..i].parse::<u32>() {
                    if is_year_number(v) {
                        continue;
                    }
                }
            }
            return true;
        }
        let ch = tail[i..].chars().next().unwrap();
        if ch.is_alphanumeric() && !ch.is_ascii_digit() {
            return true;
        }
        i += ch.len_utf8();
    }
    false
}

pub(crate) fn contains_year_hint(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
        {
            let v = (bytes[i] - b'0') as u32 * 1000
                + (bytes[i + 1] - b'0') as u32 * 100
                + (bytes[i + 2] - b'0') as u32 * 10
                + (bytes[i + 3] - b'0') as u32;
            if is_year_number(v) {
                return true;
            }
            i += 4;
            continue;
        }
        i += 1;
    }
    false
}

pub(crate) fn has_season_hint(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (b == b'S' || b == b's') && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            return true;
        }
        if matches!(b, b's' | b'S' | b'n' | b'N' | b'r' | b'R' | b't' | b'T') {
            let rb = &bytes[i..];
            if rb.len() >= 6 && rb[..6].eq_ignore_ascii_case(b"season") {
                return true;
            }
            if rb.len() >= 6 && rb[..6].eq_ignore_ascii_case(b"series") {
                return true;
            }
            if rb.len() >= 3 && rb[2] == b' ' {
                let tri = &rb[..2];
                if tri.eq_ignore_ascii_case(b"st")
                    || tri.eq_ignore_ascii_case(b"nd")
                    || tri.eq_ignore_ascii_case(b"rd")
                    || tri.eq_ignore_ascii_case(b"th")
                {
                    return true;
                }
            }
        }
        i += 1;
    }
    if bytes
        .iter()
        .any(|b| matches!(b, b'I' | b'i' | b'V' | b'v' | b'X' | b'x'))
    {
        for pat in [b"ii" as &[u8], b"iii", b"iv", b"vi", b"vii", b"viii", b"ix"] {
            if bytes.windows(pat.len()).enumerate().any(|(pos, w)| {
                w.eq_ignore_ascii_case(pat)
                    && (pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric())
                    && (pos + pat.len() == bytes.len()
                        || !bytes[pos + pat.len()].is_ascii_alphanumeric())
            }) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn has_decimal_hint(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'.'
            && i > 0
            && bytes[i - 1].is_ascii_digit()
            && i + 1 < bytes.len()
            && bytes[i + 1].is_ascii_digit()
        {
            return true;
        }
    }
    false
}

pub(crate) fn match_attached_zero_episode(work: &str) -> Option<NumberingHit> {
    static RE_ATTACHED_ZERO: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_ATTACHED_ZERO,
        r"^(.*?)(0\d{1,3})(?:v\d+)?(?:$|[._ ]+[^0-9]+)$",
    );
    let cap = re.captures(work)?;
    let prefix = cap.get(1).unwrap();
    let digits = cap.get(2).unwrap();
    let p = prefix.as_str();
    if p.is_empty() {
        return None;
    }
    let last = p.chars().next_back()?;
    if last.is_ascii_alphanumeric() && last.is_ascii() {
        // Allow alphabetic titles ending directly in a zero-padded episode
        // number, but not paths that are just digits already.
        if !last.is_ascii_alphabetic() {
            return None;
        }
    }
    if matches!(
        last,
        ' ' | '.' | '_' | '-' | '/' | '#' | '[' | '(' | '（' | '【'
    ) {
        return None;
    }
    let value = digits.as_str().parse::<u32>().ok()?;
    if is_year_number(value) || is_technical_number(value) {
        return None;
    }
    Some(NumberingHit {
        numbering: Numbering::Running {
            episodes: vec![value],
        },
        start: digits.start(),
        end: work.len(),
        strength: HitStrength::Weak,
        extra_part: None,
    })
}

pub(crate) fn roman_value(c: char) -> Option<u32> {
    match c {
        'Ⅰ' | 'I' => Some(1),
        'Ⅱ' => Some(2),
        'Ⅲ' => Some(3),
        'Ⅳ' => Some(4),
        'Ⅴ' => Some(5),
        'Ⅵ' => Some(6),
        'Ⅶ' => Some(7),
        'Ⅷ' => Some(8),
        'Ⅸ' => Some(9),
        'Ⅹ' => Some(10),
        _ => None,
    }
}

pub(crate) fn detect_roman_season_only(work: &str) -> Option<(u32, usize, usize)> {
    static RE_UNICODE_ROMAN: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&RE_UNICODE_ROMAN, r"[ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩ]");
    for m in re.find_iter(work) {
        let ch = m.as_str().chars().next()?;
        if let Some(v) = roman_value(ch) {
            return Some((v, m.start(), m.end()));
        }
    }
    // ASCII roman numerals are handled by the main season patterns when they
    // precede an episode marker; only treat the Unicode forms here.
    None
}

pub(crate) fn apply_folder_season(numbering: Numbering, folder: Option<FolderSeason>) -> Numbering {
    let Some(folder) = folder else {
        return numbering;
    };
    match numbering {
        Numbering::Running { episodes } => match folder {
            FolderSeason::Regular(season) => Numbering::Season {
                season,
                episodes,
                explicit_season: true,
            },
            FolderSeason::Special => Numbering::Season {
                season: 0,
                episodes,
                explicit_season: true,
            },
        },
        Numbering::Date {
            season: None,
            year,
            month,
            day,
            part,
            issue,
        } => Numbering::Date {
            season: match folder {
                FolderSeason::Regular(s) => Some(s),
                FolderSeason::Special => Some(0),
            },
            year,
            month,
            day,
            part,
            issue,
        },
        other => other,
    }
}

pub(crate) fn strip_folder_season(segment: &str) -> (Option<FolderSeason>, String) {
    static RE_SPECIAL: OnceLock<Regex> = OnceLock::new();
    static RE_SEASON: OnceLock<Regex> = OnceLock::new();
    static RE_S: OnceLock<Regex> = OnceLock::new();
    static RE_CN: OnceLock<Regex> = OnceLock::new();
    static RE_ND: OnceLock<Regex> = OnceLock::new();
    static RE_KO: OnceLock<Regex> = OnceLock::new();
    static RE_NQI: OnceLock<Regex> = OnceLock::new();
    static RE_ROMAN: OnceLock<Regex> = OnceLock::new();

    let special_re = re_cell(
        &RE_SPECIAL,
        r"(?i)(?:^|[^A-Za-z0-9])(specials?|sps?|特别篇|番外篇?|SP)(?:$|[^A-Za-z0-9])",
    );
    let mut season = None;
    let mut text = segment.to_owned();
    if let Some(m) = special_re.find(&text) {
        season = Some(FolderSeason::Special);
        let mut cleaned = String::with_capacity(text.len());
        cleaned.push_str(&text[..m.start()]);
        cleaned.push(' ');
        cleaned.push_str(&text[m.end()..]);
        text = cleaned;
    }
    if season.is_none() {
        if let Some(marker) = crate::naming::language_markers::find_season_markers(&text)
            .into_iter()
            .next()
        {
            season = Some(FolderSeason::Regular(marker.value));
            let mut cleaned = String::with_capacity(text.len());
            cleaned.push_str(&text[..marker.start]);
            cleaned.push(' ');
            cleaned.push_str(&text[marker.end..]);
            text = cleaned;
        }
    }
    if season.is_none() {
        let re_ko = re_cell(&RE_KO, r"시즌\s*(\d{1,2})");
        if let Some(cap) = re_ko.captures(&text) {
            if let Ok(n) = cap.get(1).unwrap().as_str().parse::<u32>() {
                season = Some(FolderSeason::Regular(n));
                let replaced = re_ko.replace_all(&text, " ").into_owned();
                text = replaced;
            }
        }
    }
    if season.is_none() {
        let re_roman = re_cell(&RE_ROMAN, r"[ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩ]");
        if let Some(m) = re_roman.find(&text) {
            if let Some(ch) = m.as_str().chars().next() {
                if let Some(n) = roman_value(ch) {
                    season = Some(FolderSeason::Regular(n));
                    let start = m.start();
                    let end = m.end();
                    text = format!("{} {}", &text[..start], &text[end..]);
                }
            }
        }
    }
    if season.is_none() {
        let re_season = re_cell(
            &RE_SEASON,
            r"(?i)(?:Season|Series|Book)[ ._-]*(one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|\d{1,2})(?:st|nd|rd|th)?",
        );
        if let Some(cap) = re_season.captures(&text) {
            if let Some(n) = cap
                .get(1)
                .and_then(|m| parse_english_season_word(m.as_str()))
            {
                season = Some(FolderSeason::Regular(n));
                text = re_season.replace_all(&text, " ").into_owned();
            }
        }
    }
    if season.is_none() {
        let re_nd = re_cell(&RE_ND, r"(?i)(\d{1,2})(?:st|nd|rd|th)[ ._-]+Season");
        if let Some(cap) = re_nd.captures(&text) {
            let n = cap.get(1).unwrap().as_str().parse::<u32>().unwrap_or(1);
            season = Some(FolderSeason::Regular(n));
            text = re_nd.replace_all(&text, " ").into_owned();
        }
    }
    if season.is_none() {
        let re_s = re_cell(&RE_S, r"(?i)(?:^|[^A-Za-z0-9])S(\d{1,2})(?:$|[^A-Za-z0-9])");
        if let Some(cap) = re_s.captures(&text) {
            let n = cap.get(1).unwrap().as_str().parse::<u32>().unwrap_or(1);
            let whole = cap.get(0).unwrap();
            let rest = &text[whole.end()..];
            if !(rest.starts_with('E') || rest.starts_with('e')) {
                season = Some(FolderSeason::Regular(n));
                let full = whole.as_str();
                let start = whole.start();
                let end = whole.end();
                if let Some(pos) = full.find('S').or_else(|| full.find('s')) {
                    let mstart = start + pos;
                    let mend = mstart + 1 + cap.get(1).unwrap().as_str().len();
                    text = format!("{} {}", &text[..mstart], &text[mend..]);
                } else {
                    text = format!("{} {}", &text[..start], &text[end..]);
                }
            }
        }
    }
    if season.is_none() && text.contains('季') {
        let re_cn = RE_CN.get_or_init(|| {
            Regex::new(&format!(r"第\s*({CN_NUM})\s*季")).expect("valid naming regex")
        });
        if let Some(cap) = re_cn.captures(&text) {
            if let Some(n) = cap.get(1).and_then(|m| parse_number_token(m.as_str())) {
                season = Some(FolderSeason::Regular(n));
                text = re_cn.replace_all(&text, " ").into_owned();
            }
        }
    }
    if season.is_none() && text.contains('季') {
        static RE_CN2: OnceLock<Regex> = OnceLock::new();
        let re_cn2 = re_cell(
            &RE_CN2,
            r"(?i)(?:^|[\s._-])([0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]{1,6})\s*季(?:$|[\s._-])",
        );
        if let Some(cap) = re_cn2.captures(&text) {
            if let Some(n) = cap.get(1).and_then(|m| parse_number_token(m.as_str())) {
                season = Some(FolderSeason::Regular(n));
                text = re_cn2.replace_all(&text, " ").into_owned();
            }
        }
    }
    if season.is_none() {
        // Bare `2期`/`某作 2期` folder is a season folder; `第N期` stays an issue marker.
        let trimmed = text.trim();
        let re_nqi = re_cell(&RE_NQI, r"^(.*?)(\d{1,2})\s*期$");
        if !trimmed.contains("第") {
            if let Some(cap) = re_nqi.captures(trimmed) {
                let prefix = cap.get(1).map(|m| m.as_str()).unwrap_or("").trim();
                let digits = cap.get(2).unwrap().as_str();
                if let Ok(n) = digits.parse::<u32>() {
                    let before = cap.get(1).unwrap().as_str();
                    let attached_ok = before.is_empty()
                        || before.ends_with([' ', '.', '_', '-'])
                        || before
                            .chars()
                            .next_back()
                            .is_some_and(|c| !c.is_ascii_digit());
                    if attached_ok && (1..=50).contains(&n) {
                        season = Some(FolderSeason::Regular(n));
                        text = if prefix.is_empty() {
                            String::new()
                        } else {
                            prefix.to_owned()
                        };
                    }
                }
            }
        }
    }
    (season, text)
}
