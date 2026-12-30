//! Records for the library wall: categories, scrubber sections and the
//! overview shown around the wall.

use serde::{Deserialize, Serialize};

/// One of the categories of the library wall. They do not overlap: movies,
/// shows and animation add up to the whole library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibraryCategory {
    /// Movies without an animation genre.
    Movie,
    /// Shows without an animation genre.
    Show,
    /// Movies and shows with an animation genre.
    Animation,
}

/// What one run of the wall is called while scrubbing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SectionLabel {
    /// `A` to `Z`, or `#`.
    Letter(String),
    /// A release year; `None` for items without one.
    Year(Option<u16>),
    /// The month items were added in, in the caller's time zone.
    Month { year: i32, month: u8 },
    /// A rating rounded to one decimal; `None` for unrated items.
    Rating(Option<f64>),
}

/// One run of equal labels in a sorted wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibrarySection {
    pub label: SectionLabel,
    /// Offset of the first item of the run, as used by a library page.
    pub start_index: u64,
}

/// Every section of a sorted wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibrarySections {
    pub sections: Vec<LibrarySection>,
    pub total: u64,
    pub revision: u64,
}

/// Number of titles released in one year.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct YearCount {
    pub year: u16,
    pub count: u64,
}

/// Number of titles with one genre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenreCount {
    pub genre: String,
    pub count: u64,
}

/// A saved source that cannot be reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineSource {
    pub source_id: u64,
    pub name: String,
    /// Titles that have a file on this source and none on a reachable one.
    pub affected_count: u64,
}

/// Scanned videos of which not one became a title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnrecognizedSummary {
    pub source_id: u64,
    pub source_name: String,
    /// The scanned folder relative to the source; empty for all of it.
    pub folder: String,
    pub video_count: u64,
}

/// What the library page shows around the wall.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryOverview {
    pub has_sources: bool,
    pub all_count: u64,
    pub movie_count: u64,
    pub show_count: u64,
    pub animation_count: u64,
    /// Newest first.
    pub years: Vec<YearCount>,
    /// Most common first.
    pub genres: Vec<GenreCount>,
    /// In the display order of the sources.
    pub offline_sources: Vec<OfflineSource>,
    /// Set when a scan has finished and the library still has no title.
    pub unrecognized: Option<UnrecognizedSummary>,
    pub revision: u64,
}
