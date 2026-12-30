//! Table-driven season and episode words for non-Chinese/non-English naming.
//!
//! All language terms live in one table and are matched through one engine so
//! accents, case, word order and spacing are handled uniformly.

use std::sync::OnceLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use super::tokens::{is_cjk_ideograph, is_technical_number, is_year_number};

struct LanguageTerms {
    season: &'static [&'static str],
    episode: &'static [&'static str],
}

const LANGUAGE_TERMS: &[LanguageTerms] = &[
    LanguageTerms {
        season: &["staffel"],
        episode: &["folge"],
    },
    LanguageTerms {
        season: &["saison"],
        episode: &["episode", "ep.", "ep"],
    },
    LanguageTerms {
        season: &["temporada"],
        episode: &["capitulo", "cap.", "cap"],
    },
    LanguageTerms {
        season: &["stagione"],
        episode: &["episodio", "puntata"],
    },
    LanguageTerms {
        season: &["temporada"],
        episode: &["episodio"],
    },
    LanguageTerms {
        season: &["сезон"],
        episode: &["серия"],
    },
    LanguageTerms {
        season: &["시즌"],
        episode: &["화", "회"],
    },
    LanguageTerms {
        season: &["seizoen"],
        episode: &["aflevering"],
    },
    LanguageTerms {
        season: &["sezon"],
        episode: &["odcinek"],
    },
    LanguageTerms {
        season: &["sezon"],
        episode: &["bolum"],
    },
    LanguageTerms {
        season: &["phan"],
        episode: &["tap"],
    },
    LanguageTerms {
        season: &["musim"],
        episode: &["episode"],
    },
    LanguageTerms {
        season: &["ซีซั่น", "ซีซัน"],
        episode: &["ตอนที่", "ตอน"],
    },
];

#[derive(Debug, Clone, Copy)]
pub(crate) struct Marker {
    pub value: u32,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LanguageMarkers {
    pub season: Option<Marker>,
    pub episode: Option<Marker>,
}

fn is_combining(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

struct FoldedText {
    text: String,
    folded_starts: Vec<usize>,
    orig_starts: Vec<usize>,
    orig_ends: Vec<usize>,
}

impl FoldedText {
    fn new(input: &str) -> Self {
        let mut text = String::with_capacity(input.len());
        let mut folded_starts = Vec::new();
        let mut orig_starts = Vec::new();
        let mut orig_ends = Vec::new();
        for (idx, ch) in input.char_indices() {
            if ch.is_ascii() {
                folded_starts.push(text.len());
                orig_starts.push(idx);
                orig_ends.push(idx + 1);
                text.push(ch.to_ascii_lowercase());
                continue;
            }
            let code = ch as u32;
            let needs_decomposition = (0x00C0..=0x024F).contains(&code)
                || (0x1E00..=0x1EFF).contains(&code)
                || code == 0x1E9E;
            if !needs_decomposition {
                for lc in ch.to_lowercase() {
                    folded_starts.push(text.len());
                    orig_starts.push(idx);
                    orig_ends.push(idx + ch.len_utf8());
                    text.push(lc);
                }
                continue;
            }
            let lowered: String = ch.to_lowercase().collect();
            for decomp in lowered.nfkd() {
                if is_combining(decomp) {
                    continue;
                }
                folded_starts.push(text.len());
                orig_starts.push(idx);
                orig_ends.push(idx + ch.len_utf8());
                text.push(decomp);
            }
        }
        Self {
            text,
            folded_starts,
            orig_starts,
            orig_ends,
        }
    }

    fn orig_start(&self, folded_pos: usize) -> Option<usize> {
        let idx = self.folded_starts.binary_search(&folded_pos).ok()?;
        self.orig_starts.get(idx).copied()
    }

    fn orig_end(&self, folded_end: usize) -> Option<usize> {
        if self.folded_starts.is_empty() {
            return Some(0);
        }
        let idx = self
            .folded_starts
            .partition_point(|start| *start < folded_end);
        if idx == 0 {
            return Some(0);
        }
        self.orig_ends.get(idx - 1).copied()
    }

    fn orig_range(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        Some((self.orig_start(start)?, self.orig_end(end)?))
    }
}

struct LanguageRegexes {
    season_word_num: Regex,
    season_num_word: Regex,
    episode_word_num: Regex,
    episode_num_word: Regex,
}

fn split_terms(terms: &[&'static str]) -> String {
    let mut all: Vec<&str> = terms.to_vec();
    all.sort_by_key(|s| std::cmp::Reverse(s.len()));
    all.dedup();
    all.into_iter()
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join("|")
}

fn language_regexes() -> &'static LanguageRegexes {
    static REGEXES: OnceLock<LanguageRegexes> = OnceLock::new();
    REGEXES.get_or_init(|| {
        let season_terms = split_terms(
            &LANGUAGE_TERMS
                .iter()
                .flat_map(|t| t.season.iter().copied())
                .collect::<Vec<_>>(),
        );
        let episode_terms = split_terms(
            &LANGUAGE_TERMS
                .iter()
                .flat_map(|t| t.episode.iter().copied())
                .collect::<Vec<_>>(),
        );
        LanguageRegexes {
            season_word_num: Regex::new(&format!(
                r"(?P<word>{season_terms})[ ._-]*(?P<num>[0-9]{{1,2}})"
            ))
            .expect("valid language season regex"),
            season_num_word: Regex::new(&format!(
                r"(?P<num>[0-9]{{1,2}})[ ._-]*(?P<word>{season_terms})"
            ))
            .expect("valid language season regex"),
            episode_word_num: Regex::new(&format!(
                r"(?P<word>{episode_terms})[ ._-]*(?P<num>[0-9]{{1,4}})"
            ))
            .expect("valid language episode regex"),
            episode_num_word: Regex::new(&format!(
                r"(?P<num>[0-9]{{1,4}})[ ._-]*(?P<word>{episode_terms})"
            ))
            .expect("valid language episode regex"),
        }
    })
}

/// Thai is written without spaces, so a marker may touch the title.
fn is_thai(c: char) -> bool {
    matches!(c as u32, 0x0E00..=0x0E7F)
}

fn boundary_before(text: &str, pos: usize) -> bool {
    match text[..pos].chars().next_back() {
        None => true,
        Some(c) => !c.is_alphanumeric() || is_cjk_ideograph(c) || is_thai(c),
    }
}

fn boundary_after(text: &str, pos: usize) -> bool {
    match text[pos..].chars().next() {
        None => true,
        Some(c) => !c.is_alphanumeric() || is_cjk_ideograph(c),
    }
}

fn collect_markers(
    word_num: &Regex,
    num_word: &Regex,
    folded: &FoldedText,
    season: bool,
) -> Vec<Marker> {
    let mut out: Vec<Marker> = Vec::new();
    let max_value = if season { 99 } else { 9999 };
    for caps in word_num.captures_iter(&folded.text) {
        let word = caps.name("word").unwrap();
        let num = caps.name("num").unwrap();
        if !boundary_before(&folded.text, word.start()) {
            continue;
        }
        if !boundary_after(&folded.text, num.end()) {
            continue;
        }
        let Ok(value) = num.as_str().parse::<u32>() else {
            continue;
        };
        if value == 0 || value > max_value {
            continue;
        }
        if !season && (is_year_number(value) || is_technical_number(value)) {
            continue;
        }
        let Some((start, end)) = folded.orig_range(word.start(), num.end()) else {
            continue;
        };
        out.push(Marker { value, start, end });
    }
    for caps in num_word.captures_iter(&folded.text) {
        let num = caps.name("num").unwrap();
        let word = caps.name("word").unwrap();
        let mut num_start = num.start();
        if !boundary_before(&folded.text, num_start) {
            // Korean honorific prefix `제1화` is one compact marker.
            if let Some((prev_idx, prev_ch)) = folded.text[..num_start].char_indices().next_back() {
                if prev_ch == '제' && boundary_before(&folded.text, prev_idx) {
                    num_start = prev_idx;
                } else {
                    continue;
                }
            } else {
                continue;
            }
        }
        if !boundary_after(&folded.text, word.end()) {
            continue;
        }
        let Ok(value) = num.as_str().parse::<u32>() else {
            continue;
        };
        if value == 0 || value > max_value {
            continue;
        }
        if !season && (is_year_number(value) || is_technical_number(value)) {
            continue;
        }
        let Some((start, end)) = folded.orig_range(num_start, word.end()) else {
            continue;
        };
        out.push(Marker { value, start, end });
    }
    out.sort_by_key(|m| (m.start, m.end));
    out.dedup_by(|a, b| a.start == b.start && a.end == b.end && a.value == b.value);
    out
}

fn dedup_overlaps(markers: Vec<Marker>) -> Vec<Marker> {
    let mut out: Vec<Marker> = Vec::new();
    for m in markers {
        if out
            .last()
            .is_some_and(|prev| m.start < prev.end && m.end <= prev.end)
        {
            continue;
        }
        out.push(m);
    }
    out
}

fn might_contain_language_marker(work: &str) -> bool {
    let bytes = work.as_bytes();
    for pair in bytes.windows(2) {
        let a = pair[0].to_ascii_lowercase();
        let b = pair[1].to_ascii_lowercase();
        if matches!(
            (a, b),
            (b's', b't')
                | (b's', b'a')
                | (b't', b'e')
                | (b's', b'e')
                | (b'm', b'u')
                | (b'p', b'h')
                | (b'f', b'o')
                | (b'e', b'p')
                | (b'c', b'a')
                | (b'p', b'u')
                | (b'a', b'f')
                | (b'o', b'd')
                | (b'b', b'o')
                | (b't', b'a')
                | (b'p', b'i')
                | (b'l', b'e')
        ) {
            return true;
        }
    }
    work.chars().any(|c| {
        matches!(
            c as u32,
            0x00C0..=0x024F
                | 0x1E00..=0x1EFF
                | 0x0400..=0x04FF
                | 0x0E00..=0x0E7F
                | 0xAC00..=0xD7AF
        )
    })
}

pub(crate) fn find_season_markers(work: &str) -> Vec<Marker> {
    if !might_contain_language_marker(work) {
        return Vec::new();
    }
    let folded = FoldedText::new(work);
    let regexes = language_regexes();
    dedup_overlaps(collect_markers(
        &regexes.season_word_num,
        &regexes.season_num_word,
        &folded,
        true,
    ))
}

pub(crate) fn find_language_markers(work: &str) -> LanguageMarkers {
    if !might_contain_language_marker(work) {
        return LanguageMarkers {
            season: None,
            episode: None,
        };
    }
    let folded = FoldedText::new(work);
    let regexes = language_regexes();
    let season = collect_markers(
        &regexes.season_word_num,
        &regexes.season_num_word,
        &folded,
        true,
    )
    .into_iter()
    .next();
    let episode = collect_markers(
        &regexes.episode_word_num,
        &regexes.episode_num_word,
        &folded,
        false,
    )
    .into_iter()
    // `Staffel 2 Folge 3`: the season's number is not also the episode's.
    .find(|e| season.is_none_or(|s| e.end <= s.start || e.start >= s.end));
    LanguageMarkers { season, episode }
}
