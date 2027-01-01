//! Records and enums describing sources, folders and scans.

use velox_model::library as model;
use velox_sources as sources;

use crate::library::{FfiFolderKind, FfiPlayState, FfiScanStatus, FfiSourceKind};

use super::errors::FfiCertificate;

/// Settings for opening the core.
use crate::quality::{ffi_badges, FfiQualityBadge};

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCoreConfig {
    pub database_path: String,
    /// Holds offline folder listings; safe for the system to empty.
    pub cache_dir: String,
    /// Preferred metadata language, for example `zh-CN` or `en-US`.
    pub language: String,
    /// Without a metadata key, build the library from file and folder names.
    #[uniffi(default = false)]
    pub library_from_names: bool,
}

/// Connection state of a source.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSourceState {
    /// Not contacted since the core was opened.
    Unknown,
    Connecting,
    Online,
    Offline,
    WrongPassword,
    CertificateUntrusted {
        certificate: FfiCertificate,
    },
    CertificateChanged {
        expected: Vec<String>,
        presented: FfiCertificate,
    },
    KeychainUnavailable,
    /// The server is reachable but the folder is gone.
    NotFound,
}

impl From<sources::SourceState> for FfiSourceState {
    fn from(value: sources::SourceState) -> Self {
        use sources::SourceState as State;
        match value {
            State::Unknown => Self::Unknown,
            State::Connecting => Self::Connecting,
            State::Online => Self::Online,
            State::Offline => Self::Offline,
            State::WrongPassword => Self::WrongPassword,
            State::CertificateUntrusted(info) => Self::CertificateUntrusted {
                certificate: info.into(),
            },
            State::CertificateChanged {
                expected,
                presented,
            } => Self::CertificateChanged {
                expected,
                presented: presented.into(),
            },
            State::KeychainUnavailable => Self::KeychainUnavailable,
            State::NotFound => Self::NotFound,
        }
    }
}

/// A source's connection state.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSourceStatus {
    pub source_id: u64,
    pub state: FfiSourceState,
    pub last_connected_at_epoch_sec: Option<i64>,
}

impl From<sources::SourceStatusInfo> for FfiSourceStatus {
    fn from(value: sources::SourceStatusInfo) -> Self {
        Self {
            source_id: value.source_id,
            state: value.state.into(),
            last_connected_at_epoch_sec: value.last_connected_at_epoch_sec,
        }
    }
}

/// A saved source. Passwords are never included.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSourceInfo {
    pub id: u64,
    pub kind: FfiSourceKind,
    pub name: String,
    /// Canonical address. For local sources this is the app's opaque address.
    pub display_address: String,
    pub username: Option<String>,
    pub state: FfiSourceState,
    pub last_connected_at_epoch_sec: Option<i64>,
    pub last_scan_at_epoch_sec: Option<i64>,
    pub last_scan_result: Option<FfiScanStatus>,
    /// Movies and shows from this source in the library.
    pub library_item_count: u64,
    /// Scan for new media each time the source comes online.
    pub check_on_open: bool,
}

impl From<velox_core::SourceInfo> for FfiSourceInfo {
    fn from(value: velox_core::SourceInfo) -> Self {
        Self {
            id: value.id,
            kind: value.kind.into(),
            name: value.name,
            display_address: value.display_address,
            username: value.username,
            state: value.state.into(),
            last_connected_at_epoch_sec: value.last_connected_at_epoch_sec,
            last_scan_at_epoch_sec: value.last_scan_at_epoch_sec,
            last_scan_result: value.last_scan_result.map(Into::into),
            library_item_count: value.library_item_count,
            check_on_open: value.check_on_open,
        }
    }
}

/// What the user typed when adding a source.
#[derive(Clone, uniffi::Record)]
pub struct FfiSourceDraft {
    /// Local, WebDAV or SMB.
    pub kind: FfiSourceKind,
    pub address: String,
    pub username: Option<String>,
    pub password: Option<String>,
    /// SMB domain or workgroup.
    pub domain: Option<String>,
    /// SHA-256 of a certificate the user has just confirmed.
    pub trusted_certificate: Option<String>,
}

/// What a successful connection found, before anything is saved.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDraftInfo {
    pub canonical_address: String,
    /// The connection is not encrypted.
    pub unencrypted: bool,
    /// Set when this address is already saved.
    pub existing_source_id: Option<u64>,
    pub suggested_name: Option<String>,
    pub username: Option<String>,
}

impl From<velox_core::DraftInfo> for FfiDraftInfo {
    fn from(value: velox_core::DraftInfo) -> Self {
        Self {
            canonical_address: value.canonical_address,
            unencrypted: value.unencrypted,
            existing_source_id: value.existing_source_id,
            suggested_name: value.suggested_name,
            username: value.username,
        }
    }
}

/// Changes to a saved source's address or login. `None` leaves a value alone.
#[derive(Clone, uniffi::Record)]
pub struct FfiConnectionUpdate {
    pub address: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Forget the stored password.
    pub clear_password: bool,
    pub domain: Option<String>,
    pub trusted_certificate: Option<String>,
}

/// A folder picked for the library while adding a source.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiFolderSelection {
    /// Path relative to the source; empty for the whole source.
    pub path: String,
    pub kind: FfiFolderKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFolderSortField {
    Name,
    Modified,
    Size,
    Duration,
}

/// Sort order of a folder listing. Folders always come first.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct FfiFolderOrder {
    pub field: FfiFolderSortField,
    pub descending: bool,
}

pub(crate) fn folder_query(order: FfiFolderOrder, show_all: bool) -> sources::FolderQuery {
    sources::FolderQuery {
        sort: match order.field {
            FfiFolderSortField::Name => sources::FolderSort::Name,
            FfiFolderSortField::Modified => sources::FolderSort::Modified,
            FfiFolderSortField::Size => sources::FolderSort::Size,
            FfiFolderSortField::Duration => sources::FolderSort::Duration,
        },
        descending: order.descending,
        show_all,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFileCategory {
    Video,
    Photo,
    Subtitle,
    Other,
}

/// One row of a folder listing.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiFolderEntry {
    pub name: String,
    pub path: String,
    pub is_folder: bool,
    /// `None` for folders.
    pub category: Option<FfiFileCategory>,
    pub size_bytes: Option<u64>,
    pub modified_at_epoch_sec: Option<i64>,
    pub hidden: bool,
    /// Folders only: whether scans include it.
    pub in_library: Option<bool>,
    pub folder_kind: Option<FfiFolderKind>,
    pub pinned: bool,
    pub file_id: Option<u64>,
    pub title: Option<String>,
    pub movie_id: Option<u64>,
    pub episode_id: Option<u64>,
    pub progress: Option<FfiPlayState>,
    pub watched: bool,
    pub duration_ms: Option<u64>,
    /// Videos only; empty for folders and other files.
    #[uniffi(default = [])]
    pub badges: Vec<FfiQualityBadge>,
}

impl From<sources::FolderEntry> for FfiFolderEntry {
    fn from(value: sources::FolderEntry) -> Self {
        // Worked out here, for the rows that are handed over.
        let badges = match value.category {
            Some(sources::FileCategory::Video) => ffi_badges(velox_metadata::file_badges(
                &value.name,
                value.quality.as_ref(),
            )),
            _ => Vec::new(),
        };
        Self {
            badges,
            name: value.name,
            path: value.path,
            is_folder: value.is_folder,
            category: value.category.map(|category| match category {
                sources::FileCategory::Video => FfiFileCategory::Video,
                sources::FileCategory::Photo => FfiFileCategory::Photo,
                sources::FileCategory::Subtitle => FfiFileCategory::Subtitle,
                sources::FileCategory::Other => FfiFileCategory::Other,
            }),
            size_bytes: value.size_bytes,
            modified_at_epoch_sec: value.modified_at_epoch_sec,
            hidden: value.hidden,
            in_library: value.in_library,
            folder_kind: value.folder_kind.map(Into::into),
            pinned: value.pinned,
            file_id: value.file_id,
            title: value.title,
            movie_id: value.movie_id,
            episode_id: value.episode_id,
            progress: value.progress.map(Into::into),
            watched: value.watched,
            duration_ms: value.duration_ms,
        }
    }
}

/// Why a listing shows older, cached content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRefreshProblem {
    WrongPassword,
    CertificateUntrusted,
    CertificateChanged,
    Offline,
    TemporarilyUnavailable,
    PermissionDenied,
    NotFound,
    Other,
}

/// The folder as known so far; each snapshot replaces the previous one. The
/// listing is over only when `next` returns nothing.
///
/// - `complete` false: the folder is still being read. The first snapshot may
///   be empty.
/// - `stale` true without a `refresh_problem`: what was read last time, shown
///   while the folder is read again. It does not mean the source is offline.
/// - `stale` true with a `refresh_problem`: reading again failed, and this is
///   still what was read last time.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiFolderSnapshot {
    pub path: String,
    pub entries: Vec<FfiFolderEntry>,
    /// False while the folder is still being read.
    pub complete: bool,
    /// Files left out because they are not videos.
    pub hidden_other_count: u64,
    pub read_at_epoch_sec: i64,
    pub read_elapsed_ms: u64,
    /// The entries come from the offline cache.
    pub stale: bool,
    /// The folder has more entries than one listing carries.
    pub truncated: bool,
    pub refresh_problem: Option<FfiRefreshProblem>,
}

impl From<sources::FolderSnapshot> for FfiFolderSnapshot {
    fn from(value: sources::FolderSnapshot) -> Self {
        use sources::RefreshError as Refresh;
        Self {
            path: value.path,
            entries: value.entries.into_iter().map(Into::into).collect(),
            complete: value.complete,
            hidden_other_count: value.hidden_other_count,
            read_at_epoch_sec: value.read_at_epoch_sec,
            read_elapsed_ms: value.read_elapsed_ms,
            stale: value.stale,
            truncated: value.truncated,
            refresh_problem: value.refresh_error.map(|error| match error {
                Refresh::WrongPassword => FfiRefreshProblem::WrongPassword,
                Refresh::CertificateUntrusted => FfiRefreshProblem::CertificateUntrusted,
                Refresh::CertificateChanged => FfiRefreshProblem::CertificateChanged,
                Refresh::Offline => FfiRefreshProblem::Offline,
                Refresh::TemporarilyUnavailable => FfiRefreshProblem::TemporarilyUnavailable,
                Refresh::PermissionDenied => FfiRefreshProblem::PermissionDenied,
                Refresh::NotFound => FfiRefreshProblem::NotFound,
                Refresh::Other => FfiRefreshProblem::Other,
            }),
        }
    }
}

/// Counts for the caption under a folder.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiFolderSummary {
    pub path: String,
    pub folder_count: u64,
    pub video_count: u64,
    pub photo_count: u64,
    pub subtitle_count: u64,
    pub other_count: u64,
    /// The account may not read this folder.
    pub locked: bool,
    pub locked_account: Option<String>,
    /// Show "2000+": counting stopped there.
    pub over_2000: bool,
    pub unreadable: bool,
}

impl From<sources::FolderSummary> for FfiFolderSummary {
    fn from(value: sources::FolderSummary) -> Self {
        Self {
            path: value.path,
            folder_count: value.folder_count,
            video_count: value.video_count,
            photo_count: value.photo_count,
            subtitle_count: value.subtitle_count,
            other_count: value.other_count,
            locked: value.locked,
            locked_account: value.locked_account,
            over_2000: value.over_2000,
            unreadable: value.unreadable,
        }
    }
}

/// A folder suggested for the library.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSuggestedFolder {
    pub path: String,
    pub name: String,
    pub kind: Option<FfiFolderKind>,
    /// Preselect this folder.
    pub selected: bool,
    pub is_root: bool,
    pub locked: bool,
    pub subfolder_count: u64,
    pub video_count: u64,
    pub photo_count: u64,
    /// False when the counts are unknown rather than zero.
    pub counts_known: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiFolderSuggestions {
    pub items: Vec<FfiSuggestedFolder>,
    /// False when the time budget ran out.
    pub complete: bool,
}

impl From<sources::FolderSuggestions> for FfiFolderSuggestions {
    fn from(value: sources::FolderSuggestions) -> Self {
        Self {
            complete: value.complete,
            items: value
                .items
                .into_iter()
                .map(|item| FfiSuggestedFolder {
                    path: item.path,
                    name: item.name,
                    kind: item.kind.map(Into::into),
                    selected: item.selected,
                    is_root: item.is_root,
                    locked: item.locked,
                    subfolder_count: item.subfolder_count,
                    video_count: item.video_count,
                    photo_count: item.photo_count,
                    counts_known: item.counts_known,
                })
                .collect(),
        }
    }
}

/// State of the metadata service during a finished scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMetadataStatus {
    Ok,
    Offline,
    /// No key is set; only file names and NFO files were used.
    NotConfigured,
    KeyRejected,
}

impl From<velox_core::MetadataStatus> for FfiMetadataStatus {
    fn from(value: velox_core::MetadataStatus) -> Self {
        match value {
            velox_core::MetadataStatus::Ok => Self::Ok,
            velox_core::MetadataStatus::Offline => Self::Offline,
            velox_core::MetadataStatus::NotConfigured => Self::NotConfigured,
            velox_core::MetadataStatus::KeyRejected => Self::KeyRejected,
        }
    }
}

/// Why a scan failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScanFailure {
    Offline,
    WrongPassword,
    /// The server's certificate needs confirmation.
    Certificate,
    KeychainUnavailable,
    NotFound,
    SourceRemoved,
    Storage,
    Other,
}

impl From<velox_core::ScanFailure> for FfiScanFailure {
    fn from(value: velox_core::ScanFailure) -> Self {
        match value {
            velox_core::ScanFailure::Offline => Self::Offline,
            velox_core::ScanFailure::WrongPassword => Self::WrongPassword,
            velox_core::ScanFailure::Certificate => Self::Certificate,
            velox_core::ScanFailure::KeychainUnavailable => Self::KeychainUnavailable,
            velox_core::ScanFailure::NotFound => Self::NotFound,
            velox_core::ScanFailure::SourceRemoved => Self::SourceRemoved,
            velox_core::ScanFailure::Storage => Self::Storage,
            velox_core::ScanFailure::Other => Self::Other,
        }
    }
}

/// Where a scan is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScanPhase {
    Queued,
    /// Reading folders; nothing recognized yet.
    Listing,
    Identifying {
        recognized: u64,
        files_done: u64,
        /// Grows until `listing_done`.
        files_total: u64,
        listing_done: bool,
    },
    Completed {
        /// Movies and shows that are new to the library.
        added: u64,
        /// Files of this source waiting for a manual match.
        unmatched: u64,
        metadata: FfiMetadataStatus,
    },
    Failed {
        reason: FfiScanFailure,
    },
    Cancelled,
}

impl FfiScanPhase {
    #[cfg(test)]
    pub(crate) fn is_final(&self) -> bool {
        matches!(
            self,
            Self::Completed { .. } | Self::Failed { .. } | Self::Cancelled
        )
    }
}

impl From<velox_core::ScanPhase> for FfiScanPhase {
    fn from(value: velox_core::ScanPhase) -> Self {
        match value {
            velox_core::ScanPhase::Queued => Self::Queued,
            velox_core::ScanPhase::Listing => Self::Listing,
            velox_core::ScanPhase::Identifying {
                recognized,
                files_done,
                files_total,
                listing_done,
            } => Self::Identifying {
                recognized,
                files_done,
                files_total,
                listing_done,
            },
            velox_core::ScanPhase::Completed {
                added,
                unmatched,
                metadata,
            } => Self::Completed {
                added,
                unmatched,
                metadata: metadata.into(),
            },
            velox_core::ScanPhase::Failed { reason } => Self::Failed {
                reason: reason.into(),
            },
            velox_core::ScanPhase::Cancelled => Self::Cancelled,
        }
    }
}

/// The latest state of a source's scan.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiScanState {
    pub source_id: u64,
    /// Scanned folder; `None` for the whole source.
    pub path: Option<String>,
    pub phase: FfiScanPhase,
}

impl From<velox_core::ScanState> for FfiScanState {
    fn from(value: velox_core::ScanState) -> Self {
        Self {
            source_id: value.source_id,
            path: value.path,
            phase: value.phase.into(),
        }
    }
}

pub(crate) fn source_kind(kind: FfiSourceKind) -> model::SourceKind {
    kind.into()
}
