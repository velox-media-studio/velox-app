//! Sorting and pinyin search helpers shared by movie and show writes.

use crate::readings;
use crate::search_index::SEP;
use pinyin::ToPinyin;
use unicode_normalization::UnicodeNormalization;

/// The most spellings kept for one title.
const MAX_SPELLINGS: usize = 16;

/// One piece of a title as it is typed in pinyin.
enum Unit {
    /// A letter or digit, and whether it starts a word.
    Plain(char, bool),
    /// A Chinese character: its readings, the likely one first.
    Han(Vec<&'static str>),
}

/// The readings of `ch`, `likely` (or else the dictionary's default) first.
fn readings_of(ch: char, default: &'static str, likely: Option<&'static str>) -> Vec<&'static str> {
    let mut all = vec![likely.unwrap_or(default)];
    for &reading in readings::readings_of(ch) {
        if !all.contains(&reading) {
            all.push(reading);
        }
    }
    all
}

/// The dictionary's spelling as it is typed.
fn typed(plain: &'static str) -> &'static str {
    match plain {
        "lü" => "lv",
        "nü" => "nv",
        "lüe" => "lve",
        "nüe" => "nve",
        other => other,
    }
}

/// The full and initial spellings of a title, each a [`SEP`]-separated list
/// with the likely one first.
///
/// At most [`MAX_SPELLINGS`] combinations are made: characters get all their
/// readings from the start of the title, and the rest keep their likely one.
fn spellings(units: &[Unit]) -> (String, String) {
    let mut widths = vec![1; units.len()];
    let mut combinations = 1;
    for (width, unit) in widths.iter_mut().zip(units) {
        if let Unit::Han(readings) = unit {
            if combinations * readings.len() <= MAX_SPELLINGS {
                *width = readings.len();
                combinations *= readings.len();
            }
        }
    }
    let mut full_all: Vec<String> = Vec::new();
    let mut initials_all: Vec<String> = Vec::new();
    for combination in 0..combinations {
        let mut rest = combination;
        let (mut full, mut initials) = (String::new(), String::new());
        for (width, unit) in widths.iter().zip(units) {
            match unit {
                Unit::Plain(ch, starts_word) => {
                    full.push(*ch);
                    if *starts_word {
                        initials.push(*ch);
                    }
                }
                Unit::Han(readings) => {
                    let reading = readings[rest % width];
                    rest /= width;
                    full.push_str(reading);
                    initials.extend(reading.chars().next());
                }
            }
        }
        if !full_all.contains(&full) {
            full_all.push(full);
        }
        if !initials_all.contains(&initials) {
            initials_all.push(initials);
        }
    }
    let separator = SEP.to_string();
    (full_all.join(&separator), initials_all.join(&separator))
}

/// Removes accents, normalizes full-width forms and lowercases text while
/// preserving word boundaries for sorting.
fn clean_for_sort(input: &str) -> String {
    if input.is_ascii() {
        return input.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(input.len());
    for ch in input.nfkd() {
        if ('\u{0300}'..='\u{036F}').contains(&ch) {
            continue;
        }
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        };
        if mapped.is_ascii() {
            out.push(mapped.to_ascii_lowercase());
        } else {
            for lower in mapped.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}

fn strip_leading_article(text: &str) -> &str {
    for article in ["the ", "an ", "a "] {
        if let Some(rest) = text.strip_prefix(article) {
            return rest.trim_start();
        }
    }
    text
}

fn strip_leading_article_ascii(text: &str) -> &str {
    let bytes = text.as_bytes();
    for article in [b"the ".as_slice(), b"an ".as_slice(), b"a ".as_slice()] {
        if bytes.len() >= article.len() && bytes[..article.len()].eq_ignore_ascii_case(article) {
            return text[article.len()..].trim_start();
        }
    }
    text
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SortFields {
    pub(crate) sort_key: String,
    /// Every full spelling, separated by [`SEP`].
    pub(crate) pinyin_full: String,
    /// Every spelling by initials, separated by [`SEP`].
    pub(crate) pinyin_initials: String,
}

/// Builds the natural sort key and pinyin search fields for a title.
pub(crate) fn sort_fields(input: &str) -> SortFields {
    let (sort_key, units) = analyze(input);
    let (pinyin_full, pinyin_initials) = spellings(&units);
    SortFields {
        sort_key,
        pinyin_full,
        pinyin_initials,
    }
}

/// The natural sort key of a title, and its pieces as typed in pinyin.
fn analyze(input: &str) -> (String, Vec<Unit>) {
    if input.is_ascii() {
        return analyze_ascii(input);
    }
    let cleaned = clean_for_sort(input);
    let text = strip_leading_article(cleaned.trim());
    let mut sort_key = String::with_capacity(text.len() + 16);
    let all: Vec<char> = text.chars().collect();
    let has_han = all.iter().any(|ch| ch.to_pinyin().is_some());
    let likely = if has_han {
        Some(readings::preferred(&all))
    } else {
        None
    };
    let mut units = Vec::with_capacity(all.len());
    let mut idx = 0;
    let mut word_start = true;
    while idx < all.len() {
        let ch = all[idx];
        if ch.is_ascii_digit() {
            let start = idx;
            idx += 1;
            while idx < all.len() && all[idx].is_ascii_digit() {
                idx += 1;
            }
            let digit_len = idx - start;
            if digit_len < 8 {
                for _ in digit_len..8 {
                    sort_key.push('0');
                }
            }
            for &d in &all[start..idx] {
                sort_key.push(d);
            }
            word_start = false;
            continue;
        }
        if let Some(pinyin) = ch.to_pinyin() {
            let preferred = likely.as_ref().and_then(|v| v[idx]);
            let readings = readings_of(ch, typed(pinyin.plain()), preferred);
            sort_key.push_str(readings[0]);
            units.push(Unit::Han(readings));
            word_start = false;
            idx += 1;
            continue;
        }
        if ch.is_alphanumeric() {
            let lower = ch.to_ascii_lowercase();
            sort_key.push(lower);
            units.push(Unit::Plain(lower, word_start));
            word_start = false;
        } else if ch.is_whitespace() || ch.is_ascii_punctuation() {
            if !sort_key.ends_with(' ') && !sort_key.is_empty() {
                sort_key.push(' ');
            }
            word_start = true;
        } else {
            // Keep emoji and non-Latin symbols in the key so symbol-only
            // titles still have a deterministic order under '#'.
            sort_key.push(ch);
            word_start = true;
        }
        idx += 1;
    }
    if sort_key.ends_with(' ') {
        sort_key.pop();
    }
    (sort_key, units)
}

fn analyze_ascii(input: &str) -> (String, Vec<Unit>) {
    let text = strip_leading_article_ascii(input.trim());
    let bytes = text.as_bytes();
    let mut sort_key = String::with_capacity(bytes.len() + 16);
    let mut units = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut word_start = true;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let len = i - start;
            if len < 8 {
                for _ in len..8 {
                    sort_key.push('0');
                }
            }
            // SAFETY: input is ASCII, so bytes[start..i] is valid UTF-8.
            sort_key.push_str(&text[start..i]);
            word_start = false;
            continue;
        }
        if b.is_ascii_alphabetic() {
            let lower = b.to_ascii_lowercase() as char;
            sort_key.push(lower);
            units.push(Unit::Plain(lower, word_start));
            word_start = false;
        } else if (b as char).is_whitespace() || b.is_ascii_punctuation() {
            if !sort_key.ends_with(' ') && !sort_key.is_empty() {
                sort_key.push(' ');
            }
            word_start = true;
        } else {
            sort_key.push(b as char);
            word_start = true;
        }
        i += 1;
    }
    if sort_key.ends_with(' ') {
        sort_key.pop();
    }
    (sort_key, units)
}

/// Uppercase A-Z jump index for a sort key, or `#` for anything else.
pub(crate) fn index_letter(sort_key: &str) -> String {
    match sort_key.chars().next() {
        Some(ch) if ch.is_ascii_alphabetic() => ch.to_ascii_uppercase().to_string(),
        _ => "#".to_string(),
    }
}

/// Natural sort key shared by folder browsing: case-insensitive, numeric runs
/// compare by value, and Chinese characters sort by pinyin.
pub fn natural_sort_key(input: &str) -> String {
    if input.is_ascii() {
        let text = strip_leading_article_ascii(input.trim());
        let bytes = text.as_bytes();
        let mut sort_key = String::with_capacity(bytes.len() + 16);
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_digit() {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let len = i - start;
                if len < 8 {
                    for _ in len..8 {
                        sort_key.push('0');
                    }
                }
                sort_key.push_str(&text[start..i]);
                continue;
            }
            if b.is_ascii_alphabetic() {
                sort_key.push(b.to_ascii_lowercase() as char);
            } else if (b as char).is_whitespace() || b.is_ascii_punctuation() {
                if !sort_key.ends_with(' ') && !sort_key.is_empty() {
                    sort_key.push(' ');
                }
            } else {
                sort_key.push(b as char);
            }
            i += 1;
        }
        if sort_key.ends_with(' ') {
            sort_key.pop();
        }
        return sort_key;
    }

    let cleaned = clean_for_sort(input);
    let text = strip_leading_article(cleaned.trim());
    let mut sort_key = String::with_capacity(text.len() + 16);
    let all: Vec<char> = text.chars().collect();
    let has_han = all.iter().any(|ch| ch.to_pinyin().is_some());
    let likely = if has_han {
        Some(readings::preferred(&all))
    } else {
        None
    };
    let mut idx = 0;
    while idx < all.len() {
        let ch = all[idx];
        if ch.is_ascii_digit() {
            let start = idx;
            idx += 1;
            while idx < all.len() && all[idx].is_ascii_digit() {
                idx += 1;
            }
            let digit_len = idx - start;
            if digit_len < 8 {
                for _ in digit_len..8 {
                    sort_key.push('0');
                }
            }
            for &d in &all[start..idx] {
                sort_key.push(d);
            }
            continue;
        }
        if let Some(pinyin) = ch.to_pinyin() {
            let reading = likely
                .as_ref()
                .and_then(|v| v[idx])
                .unwrap_or_else(|| typed(pinyin.plain()));
            sort_key.push_str(reading);
            idx += 1;
            continue;
        }
        if ch.is_alphanumeric() {
            sort_key.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() || ch.is_ascii_punctuation() {
            if !sort_key.ends_with(' ') && !sort_key.is_empty() {
                sort_key.push(' ');
            }
        } else {
            sort_key.push(ch);
        }
        idx += 1;
    }
    if sort_key.ends_with(' ') {
        sort_key.pop();
    }
    sort_key
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everyday phrases and how they are expected to sort.
    const LIKELY: &[(&str, &str)] = &[
        ("长夜", "changye"),
        ("长江", "changjiang"),
        ("长城", "changcheng"),
        ("长大衣", "zhangdayi"),
        ("成长", "chengzhang"),
        ("生长", "shengzhang"),
        ("校长", "xiaozhang"),
        ("队长", "duizhang"),
        ("长大以后", "zhangdayihou"),
        ("重庆", "chongqing"),
        ("重逢", "chongfeng"),
        ("体重", "tizhong"),
        ("沉重", "chenzhong"),
        ("重量", "zhongliang"),
        ("重要的事", "zhongyaodeshi"),
        ("行走", "xingzou"),
        ("旅行", "lvxing"),
        ("绿光", "lvguang"),
        ("女儿", "nver"),
        ("忽略", "hulve"),
        ("虐心", "nvexin"),
        ("效率", "xiaolv"),
        ("成都", "chengdu"),
        ("还原", "huanyuan"),
        ("投降", "touxiang"),
        ("主角", "zhujue"),
        ("弹药", "danyao"),
        ("朝霞", "zhaoxia"),
        ("声乐", "shengyue"),
        ("调音", "tiaoyin"),
        ("睡觉", "shuijiao"),
        ("地藏", "dizang"),
        ("薄荷", "bohe"),
        ("银行", "yinhang"),
        ("银行行长", "yinhanghangzhang"),
        ("音乐", "yinyue"),
        ("乐队", "yuedui"),
        ("快乐", "kuaile"),
        ("曾经", "cengjing"),
        ("朝代", "chaodai"),
        ("朝阳", "zhaoyang"),
        ("传说", "chuanshuo"),
        ("阿青传", "aqingzhuan"),
        ("宣传", "xuanchuan"),
        ("自传", "zizhuan"),
        ("传记片", "zhuanjipian"),
        ("弹琴", "tanqin"),
        ("导弹", "daodan"),
        ("子弹", "zidan"),
        ("调查", "diaocha"),
        ("空调", "kongtiao"),
        ("躲藏", "duocang"),
        ("西藏", "xizang"),
        ("首都", "shoudu"),
        ("都好", "douhao"),
        ("还是你", "haishini"),
        ("归还", "guihuan"),
        ("热血", "rexue"),
        ("看着我", "kanzhewo"),
        ("没有你", "meiyouni"),
        ("沉没", "chenmo"),
        ("孤单", "gudan"),
        ("复仇", "fuchou"),
        ("盛夏", "shengxia"),
        ("尽头", "jintou"),
        ("長夜", "changye"),
        ("銀行", "yinhang"),
        ("音樂", "yinyue"),
        ("著名", "zhuming"),
        ("看着你", "kanzheni"),
        ("瞭望", "liaowang"),
    ];

    #[test]
    fn a_title_sorts_by_its_likely_reading() {
        assert!(LIKELY.len() >= 40);
        for (title, expected) in LIKELY {
            assert_eq!(natural_sort_key(title), *expected, "{title}");
        }
        assert_eq!(index_letter(&natural_sort_key("长夜")), "C");
        assert_eq!(index_letter(&natural_sort_key("乐队")), "Y");
    }

    #[test]
    fn u_with_dots_sorts_as_v() {
        let mut titles = vec!["绿", "路", "落"];
        titles.sort_by_key(|title| natural_sort_key(title));
        assert_eq!(titles, ["路", "落", "绿"]);
    }

    fn spelled(list: &str) -> Vec<&str> {
        list.split(SEP).collect()
    }

    #[test]
    fn every_reading_can_be_typed() {
        for (title, full, initials) in [
            ("长夜", "zhangye", "zy"),
            ("长夜", "changye", "cy"),
            ("重庆", "zhongqing", "zq"),
            ("行走", "hangzou", "hz"),
            ("银行", "yinxing", "yx"),
            ("音乐", "yinle", "yl"),
            ("快乐", "kuaiyue", "ky"),
            ("长江 2", "zhangjiang", "zj"),
        ] {
            let fields = sort_fields(title);
            assert!(
                spelled(&fields.pinyin_full).contains(&full),
                "{title} {full}"
            );
            assert!(
                spelled(&fields.pinyin_initials).contains(&initials),
                "{title} {initials}"
            );
        }
        let fields = sort_fields("长夜");
        assert_eq!(spelled(&fields.pinyin_full)[0], "changye");
        assert_eq!(spelled(&fields.pinyin_initials)[0], "cy");
    }

    #[test]
    fn spellings_are_capped_from_the_start_of_the_title() {
        let fields = sort_fields(&"长".repeat(12));
        let full = spelled(&fields.pinyin_full);
        assert_eq!(full.len(), MAX_SPELLINGS);
        // The first four vary; the rest keep the likely reading.
        assert!(full.contains(&format!("{}{}", "zhang".repeat(4), "chang".repeat(8)).as_str()));
        assert!(!full.iter().any(|spelling| spelling.ends_with("zhang")));
    }

    #[test]
    fn literary_readings_are_not_spelled() {
        // The dictionary also reads 塔 as "da" and 鸟 as "diao".
        assert_eq!(sort_fields("塔鸟").pinyin_full, "taniao");
    }
}
