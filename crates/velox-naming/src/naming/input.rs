//! Preparation of the raw file names before the folder is analysed.

use std::sync::OnceLock;

use regex::Regex;

use super::tokens::{is_year_number, normalize_fullwidth, re_cell};
use super::{Confidence, Numbering, ParsedKind, ParsedMedia, ReleaseInfo};

/// Extensions that are neither video nor subtitle. A deny list, because names
/// without a real extension (`Movie.2019`) must still be parsed.
const NON_MEDIA_EXTENSIONS: &[&str] = &[
    "jpg",
    "jpeg",
    "png",
    "gif",
    "bmp",
    "webp",
    "tif",
    "tiff",
    "heic",
    "avif",
    "svg",
    "ico",
    "psd",
    "pdf",
    "txt",
    "nfo",
    "md",
    "doc",
    "docx",
    "xls",
    "xlsx",
    "ppt",
    "pptx",
    "rtf",
    "odt",
    "csv",
    "epub",
    "mobi",
    "azw3",
    "html",
    "htm",
    "xml",
    "json",
    "yaml",
    "yml",
    "url",
    "webloc",
    "lnk",
    "ini",
    "db",
    "log",
    "zip",
    "rar",
    "7z",
    "tar",
    "gz",
    "bz2",
    "xz",
    "mp3",
    "flac",
    "aac",
    "m4a",
    "wav",
    "ogg",
    "mka",
    "exe",
    "apk",
    "dmg",
    "pkg",
    "msi",
    "bat",
    "sh",
    "torrent",
    "sfv",
    "md5",
    "par2",
    "crdownload",
];

pub(super) fn is_non_media(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && NON_MEDIA_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

pub(super) fn is_subtitle(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        ["srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "smi"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

pub(super) fn non_media_result(name: &str) -> ParsedMedia {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    ParsedMedia {
        kind: ParsedKind::Unknown,
        titles: Vec::new(),
        year: None,
        air_date: None,
        final_season: false,
        numbering: Numbering::None,
        episode_title: None,
        part: None,
        edition: None,
        ids: Default::default(),
        release: ReleaseInfo::default(),
        confidence: Confidence::Low,
        display_name: super::titles::fallback_display_name(stem),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    DayMonth,
    MonthDay,
}

struct TrailingYearDate {
    start: usize,
    end: usize,
    first: u32,
    second: u32,
    year: u32,
}

impl TrailingYearDate {
    /// The order the numbers themselves prove, if they do.
    fn proven_order(&self) -> Option<Order> {
        if self.first > 12 {
            Some(Order::DayMonth)
        } else if self.second > 12 {
            Some(Order::MonthDay)
        } else {
            None
        }
    }

    fn to_iso(&self, order: Order) -> Option<String> {
        let (day, month) = match order {
            Order::DayMonth => (self.first, self.second),
            Order::MonthDay => (self.second, self.first),
        };
        super::numbering::valid_calendar_date(self.year, month, day)
            .then(|| format!("{:04}-{month:02}-{day:02}", self.year))
    }
}

/// Find `day-month-year` (or `month-day-year`) written with the year last.
fn trailing_year_date(name: &str) -> Option<TrailingYearDate> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?:^|[^0-9])(?:(\d{1,2})-(\d{1,2})-|(\d{1,2})\.(\d{1,2})\.|(\d{1,2})_(\d{1,2})_|(\d{1,2}) (\d{1,2}) )((?:19|20)\d{2})(?:$|[^0-9])",
    );
    if !name.contains("19") && !name.contains("20") {
        return None;
    }
    let cap = re.captures(name)?;
    let (a, b, dashed) = [(1, 2), (3, 4), (5, 6), (7, 8)]
        .into_iter()
        .enumerate()
        .find_map(|(index, (a, b))| Some((cap.get(a)?, cap.get(b)?, index == 0)))?;
    let year_match = cap.get(9)?;
    let first: u32 = a.as_str().parse().ok()?;
    let second: u32 = b.as_str().parse().ok()?;
    let year: u32 = year_match.as_str().parse().ok()?;
    if !is_year_number(year) || first == 0 || second == 0 || (first > 12 && second > 12) {
        return None;
    }
    // Outside `dd-mm-yyyy`, small numbers before a year can be an audio layout
    // or a sequel number, so ask for two-digit fields.
    if !dashed && first <= 12 && second <= 12 {
        let two_digits = a.len() == 2 && b.len() == 2;
        let spaced = name[b.end()..].starts_with([' ', '_']);
        let zero_padded = a.as_str().starts_with('0') || b.as_str().starts_with('0');
        if !two_digits || (spaced && !zero_padded) {
            return None;
        }
    }
    Some(TrailingYearDate {
        start: a.start(),
        end: year_match.end(),
        first,
        second,
        year,
    })
}

pub(super) struct RewrittenName {
    pub(super) name: String,
    /// The day and the month could be read either way.
    pub(super) guessed: bool,
}

/// Rewrite year-last dates as `yyyy-mm-dd`. Names whose two numbers are both
/// 12 or less follow the order proven elsewhere in the folder.
pub(super) fn rewrite_year_last_dates(names: &[&str]) -> Vec<Option<RewrittenName>> {
    let names: Vec<_> = names.iter().map(|name| normalize_fullwidth(name)).collect();
    let dates: Vec<Option<TrailingYearDate>> =
        names.iter().map(|name| trailing_year_date(name)).collect();
    let mut proven = dates.iter().flatten().filter_map(|d| d.proven_order());
    let folder_order = proven
        .next()
        .filter(|first| proven.all(|other| other == *first));
    names
        .iter()
        .zip(dates)
        .map(|(name, date)| {
            let date = date?;
            let own = date.proven_order();
            let order = own.or(folder_order);
            let iso = date.to_iso(order.unwrap_or(Order::DayMonth))?;
            Some(RewrittenName {
                name: format!("{}{iso}{}", &name[..date.start], &name[date.end..]),
                guessed: order.is_none() && date.first != date.second,
            })
        })
        .collect()
}
