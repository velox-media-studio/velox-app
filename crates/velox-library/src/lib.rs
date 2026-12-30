//! Library pipeline connecting scanning, naming, NFO parsing, TMDB matching
//! and database writes.

mod pipeline;
mod plan;
mod progress;
mod report;
mod resolve;
mod tmdb;
mod types;

pub use pipeline::LibraryPipeline;
pub use report::{file_report_value, write_file_report_json};
pub use types::{
    LibraryCancel, LibraryError, LibraryOptions, LibraryProgress, LibraryStage, RunReport,
    TmdbStatus,
};
