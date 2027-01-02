use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;

use super::TitleScript;

/// Compile-once regex helper. All regular expressions in the naming parser live
/// in `OnceLock` statics so they are compiled at most once per process.
pub(crate) fn re_cell(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid naming regex"))
}

pub(crate) fn normalize_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

pub(crate) fn normalize_fullwidth(s: &str) -> std::borrow::Cow<'_, str> {
    if s.is_ascii() {
        return std::borrow::Cow::Borrowed(s);
    }
    let needs = s.chars().any(|c| {
        let code = c as u32;
        (0xFF10..=0xFF19).contains(&code)
            || (0xFF21..=0xFF3A).contains(&code)
            || (0xFF41..=0xFF5A).contains(&code)
            || code == 0xFF03
            || c == '\u{3000}'
    });
    if !needs {
        return std::borrow::Cow::Borrowed(s);
    }
    let out: String = s
        .chars()
        .map(|c| {
            let code = c as u32;
            if (0xFF10..=0xFF19).contains(&code)
                || (0xFF21..=0xFF3A).contains(&code)
                || (0xFF41..=0xFF5A).contains(&code)
            {
                char::from_u32(code - 0xFEE0).unwrap_or(c)
            } else if code == 0xFF03 {
                '#'
            } else if c == '\u{3000}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    std::borrow::Cow::Owned(out)
}

pub(crate) fn is_emoji(c: char) -> bool {
    let code = c as u32;
    matches!(
        code,
        0x1F000..=0x1FAFF
            | 0x2600..=0x27BF
            | 0xFE00..=0xFE0F
            | 0x200D
            | 0x20E3
            | 0x2B00..=0x2BFF
    )
}

pub(crate) fn strip_emoji(s: &str) -> String {
    if s.is_ascii() {
        return s.to_owned();
    }
    // Emoji (including joined sequences and variation selectors) act as
    // separators, never as part of a title or a number token.
    let mut out = String::with_capacity(s.len());
    let mut in_emoji = false;
    for c in s.chars() {
        if is_emoji(c) {
            if !in_emoji {
                out.push(' ');
                in_emoji = true;
            }
        } else {
            in_emoji = false;
            out.push(c);
        }
    }
    out
}

/// Strip duplicate-file markers such as ` - 副本`, `的副本`, ` - Copy`,
/// ` copy 2` and a trailing `(1)`.
pub(crate) fn strip_copy_markers(input: &str) -> std::borrow::Cow<'_, str> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let has_marker_chars =
        input.contains('副') || input.contains('本') || input.contains('(') || input.contains('（');
    let has_copy_word = input
        .as_bytes()
        .windows(4)
        .any(|w| w.eq_ignore_ascii_case(b"copy"));
    if !has_marker_chars && !has_copy_word {
        return std::borrow::Cow::Borrowed(input);
    }
    let re = re_cell(
        &RE,
        r"(?i)(?:\s*[-–—_]\s*副本(?:\s*[\(（]\s*\d{1,3}\s*[\)）])?|的副本(?:\s*[\(（]\s*\d{1,3}\s*[\)）])?|副本(?:\s*[\(（]\s*\d{1,3}\s*[\)）])?|\s*[-–—_]\s*copy(?:\s*\d{1,3})?|\s+copy\s+\d{1,3}|\s*[\(（]\s*1\s*[\)）])(?:\s*[_\-.]\s*(?:高清|超清|中字|国语中字|简中|繁中|高码率|4K|1080p|2160p|720p|HD))*\s*$",
    );
    let mut current = input.to_owned();
    let mut changed = false;
    loop {
        let trimmed_end = current.trim_end();
        let Some(m) = re.find(trimmed_end) else {
            break;
        };
        if m.start() == 0 && current[..m.start()].trim().is_empty() {
            break;
        }
        let next = current[..m.start()].trim_end().to_owned();
        if next.is_empty() {
            break;
        }
        current = next;
        changed = true;
    }
    if changed {
        std::borrow::Cow::Owned(current)
    } else {
        std::borrow::Cow::Borrowed(input)
    }
}

pub(crate) fn trim_title_punct(s: &str) -> &str {
    fn is_sep(c: char) -> bool {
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
                    | ';'
                    | '；'
                    | '|'
                    | '/'
                    | '\\'
                    | '~'
            )
    }
    fn pair(c: char) -> Option<char> {
        match c {
            '(' => Some(')'),
            '（' => Some('）'),
            '[' => Some(']'),
            '【' => Some('】'),
            '{' => Some('}'),
            '「' => Some('」'),
            '『' => Some('』'),
            '《' => Some('》'),
            '〈' => Some('〉'),
            '“' => Some('”'),
            '‘' => Some('’'),
            _ => None,
        }
    }
    fn closing(c: char) -> Option<char> {
        match c {
            ')' => Some('('),
            '）' => Some('（'),
            ']' => Some('['),
            '】' => Some('【'),
            '}' => Some('{'),
            '」' => Some('「'),
            '』' => Some('『'),
            '》' => Some('《'),
            '〉' => Some('〈'),
            '”' => Some('“'),
            '’' => Some('‘'),
            _ => None,
        }
    }
    let mut out = s.trim();
    while let Some(first) = out.chars().next() {
        let quoteish = matches!(
            first,
            '《' | '》' | '〈' | '〉' | '「' | '」' | '『' | '』' | '“' | '”' | '‘' | '’'
        );
        let trim_first = if is_sep(first) || quoteish {
            true
        } else if let Some(close) = pair(first) {
            !out[first.len_utf8()..].contains(close)
        } else {
            closing(first).is_some()
        };
        if trim_first {
            out = &out[first.len_utf8()..];
        } else {
            break;
        }
    }
    while let Some(last) = out.chars().next_back() {
        let quoteish = matches!(
            last,
            '《' | '》' | '〈' | '〉' | '「' | '」' | '『' | '』' | '“' | '”' | '‘' | '’'
        );
        let trim_last = if is_sep(last) || quoteish {
            true
        } else if let Some(open) = closing(last) {
            !out[..out.len() - last.len_utf8()].contains(open)
        } else {
            pair(last).is_some()
        };
        if trim_last {
            out = &out[..out.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    out
}

pub(crate) fn is_cjk_ideograph(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
    )
}

pub(crate) fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF)
}

pub(crate) fn is_hangul(c: char) -> bool {
    matches!(
        c as u32,
        0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F
    )
}

pub(crate) fn is_cyrillic(c: char) -> bool {
    matches!(c as u32, 0x0400..=0x04FF)
}

pub(crate) fn is_arabic(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Script family for a single title token. Digits and punctuation are neutral
/// and handled by the caller.
pub(crate) fn token_script_family(token: &str) -> Option<ScriptFamily> {
    let mut han = false;
    let mut kana = false;
    let mut hangul = false;
    let mut latin = false;
    let mut cyrillic = false;
    let mut arabic = false;
    let mut other_letter = false;
    for ch in token.chars() {
        if is_cjk_ideograph(ch) {
            han = true;
        } else if is_kana(ch) {
            kana = true;
        } else if is_hangul(ch) {
            hangul = true;
        } else if ch.is_ascii_alphabetic() {
            latin = true;
        } else if is_cyrillic(ch) {
            cyrillic = true;
        } else if is_arabic(ch) {
            arabic = true;
        } else if ch.is_alphabetic() {
            other_letter = true;
        }
    }
    let families = [han || kana, hangul, latin, cyrillic, arabic, other_letter]
        .into_iter()
        .filter(|v| *v)
        .count();
    if families == 0 {
        return None;
    }
    if families > 1 {
        return Some(ScriptFamily::Mixed);
    }
    if han || kana {
        Some(ScriptFamily::Cjk)
    } else if hangul {
        Some(ScriptFamily::Hangul)
    } else if latin {
        Some(ScriptFamily::Latin)
    } else if cyrillic {
        Some(ScriptFamily::Cyrillic)
    } else if arabic {
        Some(ScriptFamily::Arabic)
    } else {
        Some(ScriptFamily::Other)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptFamily {
    Cjk,
    Hangul,
    Latin,
    Cyrillic,
    Arabic,
    Other,
    Mixed,
}

/// Classify a full title into a coarse script label.
pub(crate) fn classify_script(text: &str) -> TitleScript {
    let mut han = false;
    let mut kana = false;
    let mut hangul = false;
    let mut latin = false;
    let mut cyrillic = false;
    let mut arabic = false;
    let mut other = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_ascii_digit() || ch.is_ascii_punctuation() {
            continue;
        }
        if is_cjk_ideograph(ch) {
            han = true;
        } else if is_kana(ch) {
            kana = true;
        } else if is_hangul(ch) {
            hangul = true;
        } else if ch.is_ascii_alphabetic() {
            latin = true;
        } else if is_cyrillic(ch) {
            cyrillic = true;
        } else if is_arabic(ch) {
            arabic = true;
        } else if ch.is_alphabetic() {
            other = true;
        }
    }
    let count = [han || kana, hangul, latin, cyrillic, arabic, other]
        .into_iter()
        .filter(|v| *v)
        .count();
    if count > 1 {
        return TitleScript::Mixed;
    }
    if han && kana {
        TitleScript::Mixed
    } else if han {
        TitleScript::Han
    } else if kana {
        TitleScript::Kana
    } else if hangul {
        TitleScript::Hangul
    } else if latin {
        TitleScript::Latin
    } else if cyrillic {
        TitleScript::Cyrillic
    } else if arabic {
        TitleScript::Arabic
    } else {
        TitleScript::Other
    }
}

pub(crate) fn contains_han(text: &str) -> bool {
    text.chars().any(is_cjk_ideograph)
}

/// Convert a Chinese numeral (1..=999) to an integer. Also accepts Arabic
/// digits so callers can feed mixed forms.
pub(crate) fn parse_number_token(token: &str) -> Option<u32> {
    if token.is_empty() {
        return None;
    }
    if token.chars().all(|c| c.is_ascii_digit()) {
        return token.parse::<u32>().ok();
    }
    let mut total: u32 = 0;
    let mut current: u32 = 0;
    let mut saw_any = false;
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
            saw_any = true;
            continue;
        }
        match ch {
            '十' | '拾' => {
                let base = if current == 0 { 1 } else { current };
                total += base * 10;
                current = 0;
                saw_any = true;
            }
            '百' | '佰' => {
                let base = if current == 0 { 1 } else { current };
                total += base * 100;
                current = 0;
                saw_any = true;
            }
            _ => return None,
        }
    }
    if !saw_any {
        return None;
    }
    Some(total + current)
}

/// Split a stem into coarse comparison tokens. Delimiters and bracket
/// characters are removed, so `[01]` and `(01)` both yield `01`.
pub(crate) fn comparison_tokens(stem: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in stem.chars() {
        let is_sep = ch.is_whitespace()
            || matches!(
                ch,
                '[' | ']'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '【'
                    | '】'
                    | '（'
                    | '）'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
                    | '.'
                    | '_'
                    | '-'
                    | '+'
                    | '~'
                    | ','
                    | '，'
                    | '、'
                    | '|'
                    | '/'
                    | '\\'
                    | '·'
            );
        if is_sep {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

pub(crate) fn parse_episode_like_token(token: &str) -> Option<u32> {
    let bytes = token.as_bytes();
    if bytes.is_empty() || bytes.len() > 12 {
        return None;
    }
    let mut digit_end = 0;
    while digit_end < bytes.len() && bytes[digit_end].is_ascii_digit() {
        digit_end += 1;
    }
    if digit_end == 0 || digit_end > 4 {
        return None;
    }
    let rest = &token[digit_end..];
    if !rest.is_empty() {
        let mut chars = rest.chars();
        if !matches!(chars.next(), Some('v') | Some('V')) {
            return None;
        }
        let version = chars.as_str();
        if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    token[..digit_end].parse::<u32>().ok()
}

pub(crate) fn is_technical_number(value: u32) -> bool {
    matches!(value, 480 | 576 | 720 | 1080 | 2160)
}

const MIN_YEAR_LIMIT: u16 = 2027;

fn system_current_year() -> u16 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    // Howard Hinnant's civil_from_days, for UTC years without a date crate.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    u16::try_from(year).unwrap_or(1970)
}

pub(crate) fn max_year_limit_for(current_year: u16) -> u16 {
    current_year.saturating_add(1).max(MIN_YEAR_LIMIT)
}

fn max_year_limit() -> u16 {
    #[cfg(test)]
    {
        if let Some(year) = test_current_year() {
            return max_year_limit_for(year);
        }
    }
    static LIMIT: OnceLock<u16> = OnceLock::new();
    *LIMIT.get_or_init(|| max_year_limit_for(system_current_year()))
}

#[cfg(test)]
thread_local! {
    static TEST_CURRENT_YEAR: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn test_current_year() -> Option<u16> {
    TEST_CURRENT_YEAR.with(|cell| cell.get())
}

#[cfg(test)]
pub(crate) fn with_test_current_year<R>(year: u16, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<u16>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_CURRENT_YEAR.with(|cell| cell.set(self.0));
        }
    }
    let prev = TEST_CURRENT_YEAR.with(|cell| cell.replace(Some(year)));
    let _reset = Reset(prev);
    f()
}

pub(crate) fn is_year_number(value: u32) -> bool {
    (1900..=max_year_limit() as u32).contains(&value)
}

pub(crate) fn contains_ascii_ci(haystack: &str, needle_lower: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| {
        w.iter()
            .zip(n.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

pub(crate) fn lowercase_key(s: &str) -> String {
    s.chars().flat_map(|c| c.to_lowercase()).collect()
}

fn valid_calendar_parts(year: u32, month: u32, day: u32) -> bool {
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= max_day
}

/// Phone/camera clips embed a full date and a valid wall-clock time.
pub(crate) fn is_camera_timestamp_stem(stem: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"^(?:(?P<y1>(?:19|20)\d{2})(?P<m1>\d{2})(?P<d1>\d{2})|(?P<y2>(?:19|20)\d{2})[./_-](?P<m2>\d{1,2})[./_-](?P<d2>\d{1,2}))[ ._-]*(?:(?P<h1>\d{2})(?P<mi1>\d{2})(?P<s1>\d{2})|(?P<h2>\d{1,2})[.:_-](?P<mi2>\d{1,2})[.:_-](?P<s2>\d{1,2}))(?:[ ._-]*[\(（]\s*\d{1,3}\s*[\)）])?$",
    );
    let trimmed = stem.trim();
    if !trimmed
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_digit())
    {
        return false;
    }
    let Some(cap) = re.captures(trimmed) else {
        return false;
    };
    let pick = |a: &str, b: &str| -> Option<&str> {
        cap.name(a).or_else(|| cap.name(b)).map(|m| m.as_str())
    };
    let (Some(y), Some(mo), Some(d)) = (
        pick("y1", "y2").and_then(|s| s.parse::<u32>().ok()),
        pick("m1", "m2").and_then(|s| s.parse::<u32>().ok()),
        pick("d1", "d2").and_then(|s| s.parse::<u32>().ok()),
    ) else {
        return false;
    };
    let (Some(h), Some(mi), Some(s)) = (
        pick("h1", "h2").and_then(|s| s.parse::<u32>().ok()),
        pick("mi1", "mi2").and_then(|s| s.parse::<u32>().ok()),
        pick("s1", "s2").and_then(|s| s.parse::<u32>().ok()),
    ) else {
        return false;
    };
    valid_calendar_parts(y, mo, d) && h <= 23 && mi <= 59 && s <= 59
}

/// Chat and phone exports: a word for the kind of file, a date and a time,
/// e.g. `video_2024-02-11_20-15-33`.
fn is_typed_export_stem(stem: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)^(?:[a-z]+[ _.-])?(?:video|vid|movie|mov|clip|record|recording|rec|screen|screencast|capture|camera|cam|animation|live|视频|短视频|录像|录制|拍摄)[ _.-]*(?:19|20)\d{2}[-_.]?(?:0[1-9]|1[0-2])[-_.]?(?:0[1-9]|[12]\d|3[01])(?:[ _.T-]*|[ _.-]at[ _.-])(?:[01]\d|2[0-3])[-_.:h]?[0-5]\d(?:[-_.:m]?[0-5]\d)?(?:[ _.-]*\d{1,6})?(?:[ _]*[\(（]\d{1,3}[\)）])?$",
    );
    // A date and a time are at least twelve digits.
    stem.bytes().filter(u8::is_ascii_digit).count() >= 12 && re.is_match(stem)
}

/// Detect a camcorder, screen recording, or random hex garbage stem.
pub(crate) fn is_camcorder_or_garbage(stem: &str) -> bool {
    static CAM_RE: OnceLock<Regex> = OnceLock::new();
    let cam = re_cell(
        &CAM_RE,
        r"(?i)^(?:VID|IMG|DSC|PXL|MOV|MVI|MVIMG|WP|Screenshot|Screen[ _-]?Recording|录屏|屏幕录制|mmexport|新建文件夹|RPReplay[._-]?Final|DJI|GOPR|GX\d+|ch\d{1,3})(?:[ ._-]?\d{4,}|[ ._-].*|\d+)?$",
    );
    let mut trimmed = stem.trim();
    if is_camera_timestamp_stem(trimmed) || is_typed_export_stem(trimmed) {
        return true;
    }
    if trimmed
        .chars()
        .next_back()
        .is_some_and(|c| matches!(c, '清' | '字' | '中' | '率'))
    {
        loop {
            let before = trimmed;
            for suffix in [
                "_高清",
                "_超清",
                "_中字",
                "_国语中字",
                "_简中",
                "_繁中",
                "_高码率",
                "_国语",
                " 高清",
                ".高清",
                "-高清",
            ] {
                if let Some(stripped) = trimmed.strip_suffix(suffix) {
                    if !stripped.is_empty() {
                        trimmed = stripped;
                        break;
                    }
                }
            }
            if trimmed == before {
                break;
            }
        }
    }
    if cam.is_match(trimmed) {
        return true;
    }
    if trimmed.contains("视频")
        || trimmed.contains("录像")
        || trimmed.contains("录影")
        || trimmed.contains("录屏")
        || trimmed.contains("屏幕录制")
    {
        static CAM_DATE_RE: OnceLock<Regex> = OnceLock::new();
        let cam_date = re_cell(
            &CAM_DATE_RE,
            r"(?i)^\p{Han}*(?:视频|录像|录影|录屏|屏幕录制)(?:[ _.-]*)(?:\d{4}[-_.]?\d{2}[-_.]?\d{2}|\d{8,}|\d{6,})(?:$|[ _.-].*)$",
        );
        if cam_date.is_match(trimmed) {
            return true;
        }
    }

    if trimmed.starts_with("录屏")
        || trimmed.starts_with("屏幕录制")
        || trimmed.starts_with("新建文件夹")
        || trimmed.starts_with("未命名")
        || trimmed
            .as_bytes()
            .get(..8)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"untitled"))
        || trimmed
            .as_bytes()
            .get(..13)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"RPREPLAY_FINAL"))
        || trimmed
            .as_bytes()
            .get(..4)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"GOPR"))
        || trimmed
            .as_bytes()
            .get(..4)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"DJI_"))
    {
        return true;
    }
    // Phone camera clip ids and long numeric exports (timestamps, counters).
    if trimmed.len() >= 5 && trimmed.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    // A hyphenated or compact hex identifier with at least 6 hex digits and at
    // least one digit, e.g. `a8f3c0d9e1` or `a8f3-c0d9-e1b2`.
    if trimmed
        .chars()
        .all(|c| c.is_ascii_hexdigit() || matches!(c, '-' | '_' | ' '))
    {
        let compact: String = trimmed
            .chars()
            .filter(|c| *c != '-' && *c != '_' && *c != ' ')
            .collect();
        if compact.len() >= 6
            && compact.len() <= 64
            && compact.chars().all(|c| c.is_ascii_hexdigit())
            && compact.chars().any(|c| c.is_ascii_digit())
            && compact.chars().any(|c| c.is_ascii_alphabetic())
            && (compact.len() >= 8 || trimmed.contains('-'))
        {
            return true;
        }
    }
    // Short random alphanumeric ids such as `a8Fk2LqZ9x`.
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 8
        && bytes.len() <= 24
        && bytes.iter().all(|b| b.is_ascii_alphanumeric())
        && bytes.iter().any(|b| b.is_ascii_digit())
    {
        let mut transitions = 0usize;
        let mut prev_class = 0u8;
        for b in bytes {
            let class = if b.is_ascii_digit() {
                1
            } else if b.is_ascii_uppercase() {
                2
            } else {
                3
            };
            if prev_class != 0 && class != prev_class {
                transitions += 1;
            }
            prev_class = class;
        }
        if transitions >= 4
            && bytes.iter().any(|b| b.is_ascii_alphabetic())
            && bytes.iter().any(|b| b.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn year_limit_has_floor_and_tracks_current_year() {
        assert_eq!(max_year_limit_for(2024), 2027);
        assert_eq!(max_year_limit_for(2026), 2027);
        assert_eq!(max_year_limit_for(2027), 2028);
        assert_eq!(max_year_limit_for(2028), 2029);
        assert_eq!(max_year_limit_for(2034), 2035);
    }

    #[test]
    fn is_year_number_uses_the_test_current_year() {
        with_test_current_year(2026, || {
            assert!(is_year_number(2027));
            assert!(!is_year_number(2028));
            assert!(!is_year_number(2035));
        });
        with_test_current_year(2027, || {
            assert!(is_year_number(2028));
            assert!(!is_year_number(2029));
        });
        with_test_current_year(2034, || {
            assert!(is_year_number(2035));
            assert!(!is_year_number(2036));
        });
    }
}
