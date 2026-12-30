//! What the library wall needs besides its pages: the fast-scroll sections and
//! the overview around it.

use velox_model::browse as model;
use velox_model::library::LibraryFilter;

use super::{
    map_storage_error, FfiLibrary, FfiLibraryError, FfiLibraryFilter, FfiLibrarySort,
    FfiSortDirection,
};

/// The categories of the wall. They do not overlap and together make up
/// everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLibraryCategory {
    /// Films that are not animation.
    Movie,
    /// Series that are not animation.
    Show,
    /// Films and series with an animation genre.
    Animation,
}

impl From<FfiLibraryCategory> for model::LibraryCategory {
    fn from(value: FfiLibraryCategory) -> Self {
        match value {
            FfiLibraryCategory::Movie => Self::Movie,
            FfiLibraryCategory::Show => Self::Show,
            FfiLibraryCategory::Animation => Self::Animation,
        }
    }
}

/// What the titles of one section have in common.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FfiSectionLabel {
    /// Sorted by title: `A` to `Z`, or `#` for everything else.
    Letter { letter: String },
    /// Sorted by year; `None` for titles without one.
    Year { year: Option<u16> },
    /// Sorted by the date added, in the time zone that was passed in.
    Month { year: i32, month: u8 },
    /// Sorted by rating, rounded to one decimal; `None` for unrated titles.
    Rating { rating: Option<f64> },
}

impl From<model::SectionLabel> for FfiSectionLabel {
    fn from(value: model::SectionLabel) -> Self {
        match value {
            model::SectionLabel::Letter(letter) => Self::Letter { letter },
            model::SectionLabel::Year(year) => Self::Year { year },
            model::SectionLabel::Month { year, month } => Self::Month { year, month },
            model::SectionLabel::Rating(rating) => Self::Rating { rating },
        }
    }
}

/// A run of titles under one label.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiLibrarySection {
    pub label: FfiSectionLabel,
    /// Offset of the first title of the run among all pages.
    pub start_index: u64,
}

/// Where each section of the wall starts.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiLibrarySections {
    pub sections: Vec<FfiLibrarySection>,
    /// Number of titles, as in the page of the same filter.
    pub total: u64,
    /// Library revision the sections were read at. Ask again when a page
    /// reports another one.
    pub revision: u64,
}

impl From<model::LibrarySections> for FfiLibrarySections {
    fn from(value: model::LibrarySections) -> Self {
        Self {
            sections: value
                .sections
                .into_iter()
                .map(|section| FfiLibrarySection {
                    label: section.label.into(),
                    start_index: section.start_index,
                })
                .collect(),
            total: value.total,
            revision: value.revision,
        }
    }
}

/// Number of titles of one year.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiYearCount {
    pub year: u16,
    pub count: u64,
}

/// Number of titles of one genre.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGenreCount {
    /// Can be passed back as `FfiLibraryFilter.genre`.
    pub genre: String,
    pub count: u64,
}

/// A source that cannot be reached now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOfflineSource {
    pub source_id: u64,
    pub name: String,
    /// Titles with a file on this source that cannot be played from any
    /// other. A series counts only when none of its episodes can be played.
    pub affected_count: u64,
}

/// What was found when not a single title was recognized.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiUnrecognizedSummary {
    pub source_id: u64,
    pub source_name: String,
    /// The scanned folder, relative to the source; empty for its root.
    pub folder: String,
    pub video_count: u64,
}

/// Everything the library page shows around the wall.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLibraryOverview {
    pub has_sources: bool,
    pub all_count: u64,
    pub movie_count: u64,
    pub show_count: u64,
    pub animation_count: u64,
    /// Newest first. Titles without a year are in no entry.
    pub years: Vec<FfiYearCount>,
    /// The most common first.
    pub genres: Vec<FfiGenreCount>,
    /// In the order of the source list.
    pub offline_sources: Vec<FfiOfflineSource>,
    /// Only set when there are sources, no title, and a finished scan found
    /// videos.
    pub unrecognized: Option<FfiUnrecognizedSummary>,
    pub revision: u64,
}

impl From<model::LibraryOverview> for FfiLibraryOverview {
    fn from(value: model::LibraryOverview) -> Self {
        Self {
            has_sources: value.has_sources,
            all_count: value.all_count,
            movie_count: value.movie_count,
            show_count: value.show_count,
            animation_count: value.animation_count,
            years: value
                .years
                .into_iter()
                .map(|entry| FfiYearCount {
                    year: entry.year,
                    count: entry.count,
                })
                .collect(),
            genres: value
                .genres
                .into_iter()
                .map(|entry| FfiGenreCount {
                    genre: entry.genre,
                    count: entry.count,
                })
                .collect(),
            offline_sources: value
                .offline_sources
                .into_iter()
                .map(|source| FfiOfflineSource {
                    source_id: source.source_id,
                    name: source.name,
                    affected_count: source.affected_count,
                })
                .collect(),
            unrecognized: value.unrecognized.map(|summary| FfiUnrecognizedSummary {
                source_id: summary.source_id,
                source_name: summary.source_name,
                folder: summary.folder,
                video_count: summary.video_count,
            }),
            revision: value.revision,
        }
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl FfiLibrary {
    /// Where each section starts in the pages of the same filter, sort and
    /// direction. `utc_offset_minutes` is the device's offset from UTC and
    /// decides the month a title was added in.
    ///
    /// Sorting by last played has no sections and is rejected with
    /// `InvalidArgument`, as is an offset of more than a day.
    pub async fn get_library_sections(
        &self,
        filter: FfiLibraryFilter,
        sort: FfiLibrarySort,
        direction: FfiSortDirection,
        utc_offset_minutes: i32,
    ) -> Result<FfiLibrarySections, FfiLibraryError> {
        let filter: LibraryFilter = filter.into();
        let (sort, direction) = (sort.into(), direction.into());
        self.run(move |db| {
            db.get_library_sections(&filter, sort, direction, utc_offset_minutes)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Counts per category, year and genre, what each offline source takes
    /// away, and what was scanned when nothing was recognized. A library
    /// without sources gives an empty overview.
    pub async fn get_library_overview(&self) -> Result<FfiLibraryOverview, FfiLibraryError> {
        self.run(|db| {
            db.get_library_overview()
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }
}
