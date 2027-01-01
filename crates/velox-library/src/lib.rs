//! Library pipeline connecting scanning, naming, NFO parsing, TMDB matching
//! and database writes.

mod films;
mod images;
mod import;
mod media_info;
mod pipeline;
mod plan;
mod playing;
mod progress;
mod rematch;
mod report;
mod resolve;
mod server_progress;
mod sidecars;
mod tmdb;
mod types;

pub use images::{
    ImageLoadError, ImageLoader, ImageLoaderConfig, ImageSources, LoadedImage, SourceReadError,
    DEFAULT_CACHE_BYTES,
};
pub use media_info::{MediaInfoFiles, MediaInfoReader, ScanActivity};
pub use pipeline::LibraryPipeline;
pub use playing::{Playing, PlayingSource};
pub use rematch::{
    apply_custom, apply_movie, apply_show, check_key, current_match, episode_table, is_poster_path,
    restore_auto, search, split, Candidate, CurrentFile, CurrentMatch, EditError, EpisodeEdit,
    EpisodeRow, EpisodeTable, KeyCheck, RematchError, RowProblem, SearchOutcome,
};
pub use report::{file_report_value, write_file_report_json};
pub use server_progress::{PlaybackReporter, ProgressSyncError, Pull, ServerProgress};
pub use sidecars::sync_local_artwork;
pub use types::{
    LibraryCancel, LibraryError, LibraryOptions, LibraryProgress, LibraryStage, RunReport,
    TmdbStatus,
};
