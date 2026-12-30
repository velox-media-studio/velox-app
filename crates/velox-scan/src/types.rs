use std::time::Duration;
use thiserror::Error;

/// Outcome of a finished scan run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanOutcome {
    /// The source was listed completely and the database was updated.
    Completed,
    /// The user cancelled the scan or the source was removed.
    Cancelled,
    /// The source could not be reached; files were not marked missing.
    Offline,
    /// The scan failed (for example because credentials were rejected).
    Failed,
}

/// Broad reason for a failed scan, kept separate from offline/network errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanFailureKind {
    Unauthorized,
    Network,
    Other,
}

/// Sanitized failure information included in a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanFailureInfo {
    pub kind: ScanFailureKind,
    pub message: String,
}

/// A folder that could not be listed completely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableFolder {
    pub path: String,
    pub reason: String,
}

/// Kind of entry that is recognized but not supported yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedKind {
    VideoTs,
    Iso,
}

/// One entry that is recognized but not supported by the scanner yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedEntry {
    pub path: String,
    pub kind: UnsupportedKind,
}

/// Current stage reported through progress callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStage {
    Preparing,
    Scanning,
    Finishing,
    Completed,
    Cancelled,
    Offline,
    Failed,
}

/// Progress snapshot sent to progress subscribers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProgress {
    pub stage: ScanStage,
    /// Folders listed completely so far.
    pub folders_scanned: u64,
    /// Discovered folders that have not been started yet.
    pub folders_pending: u64,
    /// Candidate video files discovered so far.
    pub video_files_found: u64,
    /// Files inserted for the first time (after batch acknowledgements).
    pub files_new: u64,
    /// Known files whose metadata changed.
    pub files_changed: u64,
    /// Folder currently being listed, if any.
    pub current_folder: Option<String>,
}

/// Summary of one completed or stopped scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanReport {
    pub elapsed: Duration,
    pub folders_scanned: u64,
    /// Video files accepted by the database during the scan.
    pub files_scanned: u64,
    pub files_new: u64,
    pub files_changed: u64,
    pub files_unchanged: u64,
    pub files_moved: u64,
    pub files_marked_missing: u64,
    pub unreadable_folders: Vec<UnreadableFolder>,
    pub unsupported: Vec<UnsupportedEntry>,
    /// Entries ignored or filtered out (including unsupported entries).
    pub skipped: u64,
    pub outcome: ScanOutcome,
    pub failure: Option<ScanFailureInfo>,
    /// True when an empty scan was prevented from marking files missing.
    pub empty_scan_skipped: bool,
    /// True when stored folder attachments changed during the scan.
    pub attachments_changed: bool,
}

/// Tuning knobs for a scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Maximum number of folders listed at the same time (default 4).
    pub max_concurrent_folders: usize,
    /// Videos smaller than this are skipped (default 1 MiB).
    pub min_video_bytes: u64,
    /// Maximum number of files in one database write batch (default 500).
    pub batch_max_files: usize,
    /// Maximum delay before flushing a partial batch (default 500 ms).
    pub batch_max_delay: Duration,
    /// Extra retries for transient listing errors (default 2, so 3 attempts).
    pub max_retries: u32,
    /// Initial retry delay; doubles on each retry.
    pub retry_base_delay: Duration,
    /// Upper bound for retry delays.
    pub retry_max_delay: Duration,
    /// Depth limit relative to the scan scope for backends without directory
    /// identity (for example WebDAV). Default 32.
    pub max_depth: u32,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            max_concurrent_folders: 4,
            min_video_bytes: 1024 * 1024,
            batch_max_files: 500,
            batch_max_delay: Duration::from_millis(500),
            max_retries: 2,
            retry_base_delay: Duration::from_millis(500),
            retry_max_delay: Duration::from_secs(8),
            max_depth: 32,
        }
    }
}

/// Errors that prevent a scan from running to a report.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ScanError {
    #[error("source kind {kind} does not use file scanning")]
    UnsupportedSourceKind { kind: String },
    #[error("source {id} not found")]
    SourceNotFound { id: u64 },
    #[error("invalid scan scope: {0}")]
    InvalidScope(String),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("blocking task failed: {0}")]
    TaskFailed(String),
}
/// Normalizes and validates a folder scope relative to a source root.
pub(crate) fn normalize_scope(scope: &str) -> Result<String, ScanError> {
    if scope.is_empty() {
        return Ok(String::new());
    }
    if scope.starts_with('/')
        || scope.contains('\0')
        || scope.contains('\\')
        || scope
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic())
            && scope.as_bytes().get(1) == Some(&b':')
    {
        return Err(ScanError::InvalidScope("invalid path".to_string()));
    }
    let trimmed = scope.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(ScanError::InvalidScope("invalid path".to_string()));
    }
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(ScanError::InvalidScope(
                "path contains empty or dot segments".to_string(),
            ));
        }
    }
    Ok(trimmed.to_string())
}
