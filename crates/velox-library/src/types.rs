use std::time::Duration;
use tokio_util::sync::CancellationToken;
use velox_probe::ProbeLimits;
use velox_scan::{ScanOptions, ScanReport};

/// Pipeline tuning knobs.
#[derive(Debug, Clone)]
pub struct LibraryOptions {
    pub scan: ScanOptions,
    pub probe_limits: ProbeLimits,
    pub max_concurrent_groups: usize,
    /// Without a metadata client, add films and shows under the names their
    /// files and folders give them, instead of leaving them to be confirmed.
    /// Has no effect while a client is set.
    pub library_from_names: bool,
}

impl Default for LibraryOptions {
    fn default() -> Self {
        Self {
            scan: ScanOptions::default(),
            probe_limits: ProbeLimits::default(),
            max_concurrent_groups: 4,
            library_from_names: false,
        }
    }
}

/// Status of the metadata service during one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TmdbStatus {
    Ok,
    Offline,
    NotConfigured,
    KeyRejected,
}

impl TmdbStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TmdbStatus::Ok => "ok",
            TmdbStatus::Offline => "offline",
            TmdbStatus::NotConfigured => "not_configured",
            TmdbStatus::KeyRejected => "key_rejected",
        }
    }
}

/// Progress snapshot emitted while scanning and matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryProgress {
    /// Distinct movies and shows recognized in this run.
    pub recognized_items: u64,
    /// Files that finished matching (including reviewed and ignored files).
    pub files_done: u64,
    /// Known total number of files; grows while directory listing is running.
    pub files_total: u64,
    /// True after directory listing has finished.
    pub listing_done: bool,
    pub stage: LibraryStage,
}

/// Broad stage of a library run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryStage {
    Scanning,
    Matching,
    Completed,
    Cancelled,
    Offline,
    Failed,
}

/// Result of a library pipeline run or a pending-only run.
#[derive(Debug, Clone)]
pub struct RunReport {
    pub scan: ScanReport,
    /// Distinct movie records that received at least one newly linked file.
    pub movies_matched: u64,
    /// Distinct show records that received at least one newly linked file.
    pub shows_matched: u64,
    /// Files newly linked to episodes.
    pub episodes_linked: u64,
    /// Pending files currently in review groups for the source.
    pub files_in_review: u64,
    /// Files marked ignored in this run.
    pub files_ignored: u64,
    /// Match groups skipped after a recoverable write or task failure.
    pub skipped_groups: u64,
    pub tmdb_status: TmdbStatus,
    /// Number of HTTP requests sent to TMDB during this run.
    pub tmdb_requests: u64,
    pub elapsed: Duration,
}

/// Errors returned by the library pipeline API.
#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("scan failed: {0}")]
    Scan(#[from] velox_scan::ScanError),
    #[error("storage error: {0}")]
    Storage(#[from] velox_storage::StorageError),
    #[error("blocking task failed: {0}")]
    TaskFailed(String),
    #[error("source {id} not found")]
    SourceNotFound { id: u64 },
}

/// Cancellation token passed to pipeline methods.
pub type LibraryCancel = CancellationToken;
