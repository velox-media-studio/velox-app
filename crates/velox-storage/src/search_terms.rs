//! Reading what the user typed: words, episode numbers and match ranks.

use crate::search_index::SEP;
use crate::util::{mapped_search_chars, normalize_search, pinyin_typed, search_fold};
use rusqlite::types::Value;

pub(crate) const EXACT: u32 = 0;
pub(crate) const PREFIX: u32 = 1;
pub(crate) const PINYIN_PREFIX: u32 = 2;
pub(crate) const CONTAINS: u32 = 3;
pub(crate) const ACTOR: u32 = 4;

struct Word {
    text: String,
    /// The needle for a pinyin prefix, for words of two or more letters.
    pinyin: Option<String>,
    year: Option<i64>,
}

/// The exact and prefix needles of one spelling of the whole query.
struct Needle {
    exact: String,
    prefix: String,
    /// The needle for a pinyin prefix, for two or more letters.
    pinyin: Option<String>,
}

impl Needle {
    fn new(query: &str, typed: &str) -> Self {
        Self {
            exact: format!("{SEP}{query}{SEP}"),
            prefix: format!("{SEP}{query}"),
            pinyin: pinyin_needle(typed),
        }
    }
}

/// The words of a query. Every word has to match the same item.
pub(crate) struct Terms {
    words: Vec<Word>,
    needles: Vec<Needle>,
}

fn eligible_pinyin(word: &str) -> bool {
    word.len() >= 2 && word.bytes().all(|byte| byte.is_ascii_alphabetic())
}

fn pinyin_needle(typed: &str) -> Option<String> {
    eligible_pinyin(typed).then(|| format!("{SEP}{typed}"))
}

fn year_of(word: &str) -> Option<i64> {
    (word.len() == 4 && word.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| word.parse().ok())
        .flatten()
}

impl Terms {
    /// `None` when there is nothing to search for.
    pub(crate) fn new<'a>(words: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let raw: Vec<&str> = words.into_iter().collect();
        // Punctuation between words means nothing, unless it is all there is.
        let symbols_only = raw.iter().all(|word| normalize_search(word).is_empty());
        // Each word as text, and as pinyin would be typed.
        let (words, typed): (Vec<Word>, Vec<String>) = raw
            .iter()
            .filter(|word| symbols_only || !normalize_search(word).is_empty())
            .map(|word| (search_fold(word), search_fold(&pinyin_typed(word))))
            .filter(|(text, _)| !text.is_empty())
            .map(|(text, typed)| {
                let word = Word {
                    pinyin: pinyin_needle(&typed),
                    year: year_of(&text),
                    text,
                };
                (word, typed)
            })
            .unzip();
        if words.is_empty() {
            return None;
        }
        let all: String = words.iter().map(|word| word.text.as_str()).collect();
        let without_years: String = words
            .iter()
            .filter(|word| word.year.is_none())
            .map(|word| word.text.as_str())
            .collect();
        let typed_all: String = typed.concat();
        let typed_without_years: String = words
            .iter()
            .zip(&typed)
            .filter(|(word, _)| word.year.is_none())
            .map(|(_, typed)| typed.as_str())
            .collect();
        let mut needles = vec![Needle::new(&all, &typed_all)];
        if !without_years.is_empty() && without_years != all {
            needles.push(Needle::new(&without_years, &typed_without_years));
        }
        Some(Self { words, needles })
    }

    /// An SQL condition that holds when every word matches the row, pushing
    /// its parameters.
    pub(crate) fn condition(
        &self,
        text: &str,
        pinyin: Option<&str>,
        year: Option<&str>,
        params: &mut Vec<Value>,
    ) -> String {
        let conditions: Vec<String> = self
            .words
            .iter()
            .map(|word| {
                let mut any = vec![format!("instr({text}, ?) > 0")];
                params.push(Value::Text(word.text.clone()));
                if let (Some(column), Some(needle)) = (pinyin, &word.pinyin) {
                    any.push(format!("instr({column}, ?) > 0"));
                    params.push(Value::Text(needle.clone()));
                }
                if let (Some(column), Some(value)) = (year, word.year) {
                    any.push(format!("{column} = ?"));
                    params.push(Value::Integer(value));
                }
                format!("({})", any.join(" OR "))
            })
            .collect();
        conditions.join(" AND ")
    }

    /// How well a matching row matches: exact, prefix, pinyin prefix or
    /// somewhere inside.
    pub(crate) fn rank(&self, text: &str, pinyin: &str) -> u32 {
        let mut rank = CONTAINS;
        for needle in &self.needles {
            if text.contains(&needle.exact) {
                return EXACT;
            }
            if text.contains(&needle.prefix) {
                rank = rank.min(PREFIX);
            } else if needle
                .pinyin
                .as_ref()
                .is_some_and(|typed| pinyin.contains(typed))
            {
                rank = rank.min(PINYIN_PREFIX);
            }
        }
        rank
    }
}

/// A query of the form "show name plus episode number".
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct EpisodeQuery {
    pub show_words: Vec<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

fn chinese_number(text: &[char]) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    if text.iter().all(char::is_ascii_digit) {
        return text.iter().collect::<String>().parse().ok();
    }
    let (mut total, mut digit) = (0u32, 0u32);
    for &ch in text {
        match ch {
            '零' | '〇' => digit = 0,
            '一' => digit = 1,
            '二' | '两' | '兩' => digit = 2,
            '三' => digit = 3,
            '四' => digit = 4,
            '五' => digit = 5,
            '六' => digit = 6,
            '七' => digit = 7,
            '八' => digit = 8,
            '九' => digit = 9,
            '十' => {
                total = total.checked_add(digit.max(1) * 10)?;
                digit = 0;
            }
            '百' => {
                total = total.checked_add(digit.max(1) * 100)?;
                digit = 0;
            }
            _ => return None,
        }
    }
    total.checked_add(digit)
}

/// Takes every "第 N 季" and "第 N 集" out of the query.
fn take_chinese_markers(chars: &[char]) -> (String, Option<u32>, Option<u32>) {
    let (mut rest, mut season, mut episode) = (String::new(), None, None);
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '第' {
            let mut end = at + 1;
            let mut number = Vec::new();
            while end < chars.len() && !"季集话話".contains(chars[end]) && number.len() <= 5 {
                if !chars[end].is_whitespace() {
                    number.push(chars[end]);
                }
                end += 1;
            }
            if end < chars.len() {
                if let Some(value) = chinese_number(&number) {
                    match chars[end] {
                        '季' => season = Some(value),
                        '集' | '话' | '話' => episode = Some(value),
                        _ => {
                            rest.push(chars[at]);
                            at += 1;
                            continue;
                        }
                    }
                    rest.push(' ');
                    at = end + 1;
                    continue;
                }
            }
        }
        rest.push(chars[at]);
        at += 1;
    }
    (rest, season, episode)
}

fn number(text: &str, digits: usize) -> Option<u32> {
    (!text.is_empty() && text.len() <= digits && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// Recognises "第七个信号 3", "signal s02e03" and "第七个信号 第2季第3集".
pub(crate) fn parse_episode_query(query: &str) -> Option<EpisodeQuery> {
    let chars = mapped_search_chars(query);
    let (rest, mut season, mut episode) = take_chinese_markers(&chars);
    let tokens: Vec<&str> = rest
        .split(|ch: char| ch.is_whitespace() || matches!(ch, '.' | '_' | '-'))
        .filter(|token| !token.is_empty())
        .collect();
    let mut words = Vec::new();
    let mut season_token = None;
    for token in &tokens {
        let both = token
            .strip_prefix('s')
            .and_then(|r| r.split_once('e'))
            .and_then(|(s, e)| Some((number(s, 2)?, number(e, 4)?)));
        let only_episode = token
            .strip_prefix("ep")
            .or_else(|| token.strip_prefix('e'))
            .and_then(|e| number(e, 4));
        let only_season = token.strip_prefix('s').and_then(|s| number(s, 2));
        if let Some((s, e)) = both {
            (season, episode) = (Some(s), Some(e));
        } else if let Some(e) = only_episode {
            episode = Some(e);
        } else if only_season.is_some() && season_token.is_none() {
            season_token = Some((words.len(), *token, only_season));
        } else {
            words.push(*token);
        }
    }
    // "s2" alone is a word of a title; beside an episode it is a season.
    if let Some((at, token, value)) = season_token {
        if episode.is_some() {
            season = value;
        } else {
            words.insert(at, token);
        }
    }
    if season.is_none() && episode.is_none() && words.len() >= 2 {
        if let Some(value) = words.last().and_then(|last| number(last, 4)) {
            if !(1900..=2099).contains(&value) {
                episode = Some(value);
                words.pop();
            }
        }
    }
    if words.is_empty() || (season.is_none() && episode.is_none()) {
        return None;
    }
    Some(EpisodeQuery {
        show_words: words.into_iter().map(str::to_string).collect(),
        season,
        episode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(words: &[&str], season: Option<u32>, episode: Option<u32>) -> Option<EpisodeQuery> {
        Some(EpisodeQuery {
            show_words: words.iter().map(|word| word.to_string()).collect(),
            season,
            episode,
        })
    }

    #[test]
    fn episode_numbers_are_read_in_every_form() {
        for (query, expected) in [
            ("第七个信号 3", parsed(&["第七个信号"], None, Some(3))),
            ("signal s02e03", parsed(&["signal"], Some(2), Some(3))),
            ("Signal S2E3", parsed(&["signal"], Some(2), Some(3))),
            ("signal s02 e03", parsed(&["signal"], Some(2), Some(3))),
            ("signal.s02e03", parsed(&["signal"], Some(2), Some(3))),
            (
                "第七个信号 第2季第3集",
                parsed(&["第七个信号"], Some(2), Some(3)),
            ),
            (
                "第七个信号第二季 第 十二 集",
                parsed(&["第七个信号"], Some(2), Some(12)),
            ),
            ("第七个信号 第3话", parsed(&["第七个信号"], None, Some(3))),
            ("第七个信号 第2季", parsed(&["第七个信号"], Some(2), None)),
            (
                "ｓｉｇｎａｌ　Ｓ０２Ｅ０３",
                parsed(&["signal"], Some(2), Some(3)),
            ),
        ] {
            assert_eq!(parse_episode_query(query), expected, "{query}");
        }
    }

    #[test]
    fn a_number_is_not_always_an_episode() {
        for query in [
            "3",
            "第3集",
            "第",
            "第三个人",
            "signal 2025",
            "galaxy s2",
            "s02e03",
        ] {
            assert_eq!(parse_episode_query(query), None, "{query}");
        }
    }
}
