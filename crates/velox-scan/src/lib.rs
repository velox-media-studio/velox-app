//! First-stage media library scanning: list files from a file source, store
//! videos and companion files in the library database, and report progress.
//!
//! This crate intentionally does not parse file names, probe media streams or
//! contact metadata services.

mod coordinator;
pub mod media;
mod progress;
mod scanner;
mod types;

pub use coordinator::ScanCoordinator;
pub use types::{
    ScanError, ScanFailureInfo, ScanFailureKind, ScanOptions, ScanOutcome, ScanProgress,
    ScanReport, ScanStage, UnreadableFolder, UnsupportedEntry, UnsupportedKind,
};

use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use velox_protocol::FileSystem;
use velox_storage::VeloxDatabase;

/// Scans one source (or a folder scope inside it) into the library database.
///
/// `scope` is a folder path relative to the source; the empty string scans the
/// whole source. Progress updates are rate limited to at most five per second
/// and the last update is always delivered. The callback runs on a dedicated
/// thread so a slow or panicking callback cannot block or corrupt the scan.
pub async fn scan_source(
    fs: Arc<dyn FileSystem>,
    db: Arc<VeloxDatabase>,
    source_id: u64,
    scope: impl Into<String>,
    options: ScanOptions,
    cancel: CancellationToken,
    progress: impl FnMut(ScanProgress) + Send + 'static,
) -> Result<ScanReport, ScanError> {
    scanner::scan_source_impl(
        fs,
        db,
        source_id,
        scope.into(),
        options,
        cancel,
        progress,
        None,
    )
    .await
}

/// Scans one source and also invokes `on_folder_ready` after every folder's
/// files and attachments have been written to the database.
///
/// The callback runs on the scan task; keep it non-blocking (for example send
/// the folder path to a channel).
#[allow(clippy::too_many_arguments)]
pub async fn scan_source_with_folder_events(
    fs: Arc<dyn FileSystem>,
    db: Arc<VeloxDatabase>,
    source_id: u64,
    scope: impl Into<String>,
    options: ScanOptions,
    cancel: CancellationToken,
    progress: impl FnMut(ScanProgress) + Send + 'static,
    on_folder_ready: impl FnMut(String) + Send + 'static,
) -> Result<ScanReport, ScanError> {
    scanner::scan_source_impl(
        fs,
        db,
        source_id,
        scope.into(),
        options,
        cancel,
        progress,
        Some(Box::new(on_folder_ready)),
    )
    .await
}
