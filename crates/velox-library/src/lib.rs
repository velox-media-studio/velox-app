//! Library pipeline connecting scanning, naming, NFO parsing, TMDB matching
//! and database writes.

mod images;
mod pipeline;
mod plan;
mod progress;
mod report;
mod resolve;
mod sidecars;
mod tmdb;
mod types;

pub use images::{
    ImageLoadError, ImageLoader, ImageLoaderConfig, ImageSources, LoadedImage, PlayingSource,
    SourceReadError, DEFAULT_CACHE_BYTES,
};
pub use pipeline::LibraryPipeline;
pub use report::{file_report_value, write_file_report_json};
pub use sidecars::sync_local_artwork;
pub use types::{
    LibraryCancel, LibraryError, LibraryOptions, LibraryProgress, LibraryStage, RunReport,
    TmdbStatus,
};
