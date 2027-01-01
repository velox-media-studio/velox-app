//! Folder-aware media naming parser.
//!
//! The parser is deliberately pure and side-effect free: it works on a
//! relative folder path plus the video file names inside that folder.

mod folder_numbers;
mod folder_prefix;
mod folder_roles;
mod folders;
mod input;
mod language_markers;
mod library_names;
mod numbering;
mod protected_titles;
pub(crate) mod release;
mod roman_seasons;
mod title_checks;
mod titles;
pub(crate) mod tokens;

pub use library_names::{
    folder_film_title, is_capture_folder, is_capture_stem, is_descriptive_title, is_dvd_stem,
    is_number_title,
};
pub(crate) use release::{legacy_audio_tag, legacy_hdr_tag};

use serde::{Deserialize, Serialize};
use velox_model::library::FolderKind;
use velox_model::HdrFormat;

/// What kind of media item a file represents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParsedKind {
    Movie,
    Episode,
    Extra(ExtraKind),
    Disc,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExtraKind {
    Trailer,
    Featurette,
    Sample,
    Menu,
    CleanOpening,
    CleanEnding,
    Promo,
    Creditless,
    Other,
}

/// Coarse script classification of a title candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TitleScript {
    Han,
    Kana,
    Hangul,
    Latin,
    Cyrillic,
    Arabic,
    Mixed,
    Other,
}

/// Where a title candidate came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TitleOrigin {
    File,
    /// Folder depth counted from the file's own folder (1 = immediate parent).
    Folder(usize),
    /// A looser title variant that keeps material removed as a year/tag.
    Loose,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedTitle {
    pub text: String,
    pub script: TitleScript,
    pub origin: TitleOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AirDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Numbering {
    None,
    Season {
        season: u32,
        episodes: Vec<u32>,
        explicit_season: bool,
    },
    /// Numbered episodes where the season is not visible (common for anime).
    Running {
        episodes: Vec<u32>,
    },
    Date {
        season: Option<u32>,
        year: u16,
        month: u8,
        day: u8,
        part: Option<u32>,
        issue: Option<u32>,
    },
    Special {
        number: Option<u32>,
        label: String,
    },
    /// A broadcast day without a year, as variety shows are often named.
    MonthDay {
        season: Option<u32>,
        month: u8,
        day: u8,
        part: Option<u32>,
        issue: Option<u32>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalIds {
    pub tmdb: Option<u64>,
    pub imdb: Option<String>,
    pub tvdb: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub resolution: Option<String>,
    pub hdr: Vec<HdrFormat>,
    pub source: Option<String>,
    pub video_codec: Option<String>,
    pub audio: Vec<String>,
    pub release_group: Option<String>,
    pub subtitle_languages: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMedia {
    pub kind: ParsedKind,
    pub titles: Vec<ParsedTitle>,
    pub year: Option<u16>,
    pub air_date: Option<AirDate>,
    pub final_season: bool,
    pub numbering: Numbering,
    pub episode_title: Option<String>,
    pub part: Option<u32>,
    pub edition: Option<String>,
    pub ids: ExternalIds,
    pub release: ReleaseInfo,
    pub confidence: Confidence,
    pub display_name: String,
}

/// A file name without its extension and without quality, edition, copy and
/// external id markers; part markers are removed too when `has_part` is set.
/// Files that leave the same text here are variants of one another.
pub fn base_file_stem(name: &str, has_part: bool) -> String {
    static EDITION: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static PART: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let stem = match name.rfind('.') {
        Some(index) if index > 0 => &name[..index],
        _ => name,
    };
    let mut text = titles::strip_ids_and_edition(stem).work;
    let edition = tokens::re_cell(
        &EDITION,
        r"(?i)(?:^|[ ._\-\[(（])(?:director'?s?[ ._-]?cut|extended(?:[ ._-](?:cut|edition))?|theatrical(?:[ ._-]cut)?|unrated|uncut|remastered|导演剪辑版|加长版|未删减版|完整版|修复版|重制版)[\])）]?",
    );
    text = edition.replace_all(&text, " ").into_owned();
    if has_part {
        let part = tokens::re_cell(
            &PART,
            r"(?i)(?:(?:^|[ ._\-\[(])(?:cd|dvd|dis[ck]|part|pt)[ ._-]?\d{1,2}[\])]?|[ ._\-\[(（]*[上中下](?:集|部)?[\])）]?$)",
        );
        text = part.replace_all(&text, " ").into_owned();
    }
    if let Some(start) = release::find_release_start(&text) {
        text.truncate(start);
    }
    tokens::strip_copy_markers(&text)
        .trim_end_matches([' ', '.', '_', '-', '[', '(', '（'])
        .trim()
        .to_owned()
}

/// Parse every video file in one folder together.
///
/// `folder` is the path relative to the source root, separated by `/`; the
/// root itself is the empty string. `file_names` are the video and subtitle
/// file names in that folder, and the returned vector matches them one-to-one
/// in order. Any other file comes back as [`ParsedKind::Unknown`] with low
/// confidence and takes no part in judging its siblings.
pub fn parse_folder(folder: &str, file_names: &[&str], kind: FolderKind) -> Vec<ParsedMedia> {
    let media: Vec<&str> = file_names
        .iter()
        .copied()
        .filter(|name| !input::is_non_media(name))
        .collect();
    let dates = if kind == FolderKind::Movie || folders::is_movie_path(folder) {
        Vec::new()
    } else {
        input::rewrite_year_last_dates(&media)
    };
    let prepared: Vec<&str> = media
        .iter()
        .enumerate()
        .map(|(i, name)| match dates.get(i) {
            Some(Some(rewritten)) => rewritten.name.as_str(),
            _ => name,
        })
        .collect();
    let mut parsed = folders::parse_folder_impl(folder, &prepared, kind);
    for (result, date) in parsed.iter_mut().zip(&dates) {
        if date.as_ref().is_some_and(|d| d.guessed) {
            result.confidence = Confidence::Low;
        }
    }
    let mut parsed = parsed.into_iter();
    file_names
        .iter()
        .filter_map(|name| {
            if input::is_non_media(name) {
                Some(input::non_media_result(name))
            } else {
                parsed.next()
            }
        })
        .collect()
}

/// For a folder name that stands for a season, what else the name says: empty
/// for a bare `Season 1`, the show's title for `Some Show S01`. `None` when the
/// name names no season.
pub fn season_folder_title(name: &str) -> Option<String> {
    let (season, rest) = numbering::strip_folder_season(name);
    season?;
    let words: Vec<&str> = rest
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty() && !titles::is_pure_release_or_season(word))
        .collect();
    Some(words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::tokens::with_test_current_year;
    use super::*;
    use velox_model::library::FolderKind;

    fn first_parsed(file: &str) -> ParsedMedia {
        parse_folder("", &[file], FolderKind::Auto)
            .into_iter()
            .next()
            .unwrap()
    }

    #[test]
    fn parse_year_limit_tracks_current_year() {
        with_test_current_year(2026, || {
            let p = first_parsed("风铃纪事.2028.mkv");
            assert_eq!(p.year, None);
            assert_eq!(p.titles.first().unwrap().text, "风铃纪事 2028");
            let p = first_parsed("长桥旧事.2035.mkv");
            assert_eq!(p.year, None);
        });
        with_test_current_year(2027, || {
            let p = first_parsed("风铃纪事.2028.mkv");
            assert_eq!(p.year, Some(2028));
            assert_eq!(p.titles.first().unwrap().text, "风铃纪事");
        });
        with_test_current_year(2034, || {
            let p = first_parsed("长桥旧事.2035.mkv");
            assert_eq!(p.year, Some(2035));
            assert_eq!(p.titles.first().unwrap().text, "长桥旧事");
        });
    }

    #[test]
    fn date_checks_use_the_same_year_limit() {
        with_test_current_year(2026, || {
            assert!(super::numbering::detect_full_date("2028-03-04").is_none());
            assert!(super::numbering::detect_short_date("280304").is_none());
        });
        with_test_current_year(2027, || {
            assert_eq!(
                super::numbering::detect_full_date("2028-03-04").map(|d| d.year),
                Some(2028)
            );
            assert_eq!(
                super::numbering::detect_short_date("280304").map(|d| d.year),
                Some(2028)
            );
        });
        with_test_current_year(2034, || {
            assert_eq!(
                super::numbering::detect_full_date("2035-01-02").map(|d| d.year),
                Some(2035)
            );
        });
    }

    #[test]
    fn title_number_follows_year_limit() {
        with_test_current_year(2026, || {
            let p = first_parsed("侦探社2046.S01E01.mkv");
            assert_eq!(p.titles.first().unwrap().text, "侦探社2046");
            assert_eq!(p.year, None);
        });
        with_test_current_year(2050, || {
            let p = first_parsed("侦探社2046.S01E01.mkv");
            assert_eq!(p.titles.first().unwrap().text, "侦探社");
            assert_eq!(p.year, Some(2046));
        });
    }
}
