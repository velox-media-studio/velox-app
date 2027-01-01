//! Types for the local media library database.
//!
//! These types describe sources, scanned files, movies, shows, episodes,
//! people, cached images, home screen entries and library queries.

pub use crate::browse::{
    GenreCount, LibraryCategory, LibraryOverview, LibrarySection, LibrarySections, OfflineSource,
    SectionLabel, UnrecognizedSummary, YearCount,
};
use crate::quality::{AudioKind, QualityBadge, QualityFacts};
use crate::HdrFormat;
use serde::{Deserialize, Serialize};

/// Kind of a configured media source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    Local,
    Smb,
    Webdav,
    Jellyfin,
    Emby,
    Plex,
}

/// Outcome of the last scan started for a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanStatus {
    Completed,
    Interrupted,
    Failed,
}

/// How a media item was matched to external metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchStatus {
    Auto,
    Manual,
    Unmatched,
}

/// Input for creating or updating a source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceInput {
    pub kind: SourceKind,
    pub name: String,
    pub address: String,
    /// Opaque non-sensitive options (for example JSON). Never store secrets here.
    pub options: String,
    /// Name of the keychain entry holding the secret, if any. Secrets are never stored in SQLite.
    pub credential_ref: Option<String>,
}

/// A configured media source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub id: u64,
    pub kind: SourceKind,
    pub name: String,
    pub address: String,
    pub options: String,
    pub credential_ref: Option<String>,
    pub sort_order: i64,
    pub available: bool,
    pub last_scan_at_epoch_sec: Option<i64>,
    pub last_scan_status: Option<ScanStatus>,
    pub last_scan_message: Option<String>,
    pub created_at_epoch_sec: i64,
    /// Last time the source was known to be connected, persisted across restarts.
    pub last_connected_at_epoch_sec: Option<i64>,
    /// When a scan of the whole source first finished, titles recognized and
    /// all; unlike `last_scan_status` it is not written while they still are
    /// being recognized, and later scans leave it alone.
    pub first_full_scan_at_epoch_sec: Option<i64>,
}

/// Result of removing a source, distinguishing a missing source from a
/// source that had no credential reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedSource {
    pub credential_ref: Option<String>,
}

/// Technical metadata probed from a media file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMetadata {
    pub size_bytes: u64,
    pub modified_at_epoch_sec: Option<i64>,
    pub etag: Option<String>,
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub hdr_format: Option<HdrFormat>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
}

/// Result of probing a media file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileProbe {
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub hdr_format: Option<HdrFormat>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
    pub bit_rate_bps: Option<u64>,
    pub has_atmos: bool,
    /// Thousandths of a frame per second of the video track.
    pub frame_rate_milli: Option<u32>,
    /// HDR10+ data is present, also next to Dolby Vision.
    pub has_hdr10_plus: bool,
    /// The best sound among the audio tracks that are not commentaries.
    pub best_audio: Option<AudioKind>,
    /// Channels of that track, or of the default one without such a track.
    pub best_audio_channels: Option<u32>,
    pub tracks: Vec<FileTrack>,
}

/// Kind of a media track stored for a probed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

impl TrackKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TrackKind::Video => "video",
            TrackKind::Audio => "audio",
            TrackKind::Subtitle => "subtitle",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "video" => Some(TrackKind::Video),
            "audio" => Some(TrackKind::Audio),
            "subtitle" => Some(TrackKind::Subtitle),
            _ => None,
        }
    }
}

/// One stream reported by file probing or as an external subtitle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTrack {
    pub kind: TrackKind,
    pub order: u32,
    pub stream_index: u32,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
    pub profile: Option<String>,
    pub channels: Option<u32>,
    pub is_default: bool,
    pub is_forced: bool,
    pub is_external: bool,
    pub external_path: Option<String>,
}

/// How a file's automatic matching is handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FileMatchState {
    #[default]
    Pending,
    Auto,
    Manual,
    Ignored,
}

/// A file known to the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryFile {
    /// The name to show instead of the path, for a file whose path is made of
    /// ids.
    #[serde(default)]
    pub display_name: Option<String>,
    pub id: u64,
    pub source_id: u64,
    pub locator: String,
    /// Parent folder relative to the source, empty for the source root.
    pub folder: String,
    pub metadata: FileMetadata,
    pub first_seen_at_epoch_sec: i64,
    pub missing_since_epoch_sec: Option<i64>,
    pub match_state: FileMatchState,
    pub in_library: bool,
}

impl LibraryFile {
    /// The path to show, or to read a name from.
    pub fn shown_path(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.locator)
    }
}

/// A file reported by a running scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannedFile {
    pub locator: String,
    pub size_bytes: u64,
    pub modified_at_epoch_sec: Option<i64>,
    pub etag: Option<String>,
}

/// A running scan session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSession {
    pub id: u64,
    pub source_id: u64,
    /// Folder scope relative to the source; empty means the whole source.
    pub scope: String,
    pub started_at_epoch_sec: i64,
}

/// A possible rename or move pairing an unseen old file with a new file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveCandidate {
    pub old_file_id: u64,
    pub old_locator: String,
    pub old_size_bytes: u64,
    pub old_modified_at_epoch_sec: Option<i64>,
    pub new_file_id: u64,
    pub new_locator: String,
    pub new_size_bytes: u64,
    pub new_modified_at_epoch_sec: Option<i64>,
}

/// A move pairing confirmed by the scanner and applied atomically by
/// [`crate::library::ScanFinish`] handling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedMove {
    pub old_file_id: u64,
    pub new_file_id: u64,
}

/// A scanned file that was rejected before writing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    pub locator: String,
    pub reason: String,
}

/// Result of writing one scan batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanBatchResult {
    pub scan_id: u64,
    /// File ids discovered for the first time in this scan.
    pub new_file_ids: Vec<u64>,
    /// File ids whose stored metadata changed.
    pub changed_file_ids: Vec<u64>,
    /// File ids that were already known with identical metadata.
    pub unchanged_file_ids: Vec<u64>,
    /// Invalid entries skipped without aborting the rest of the batch.
    pub skipped: Vec<SkippedFile>,
}

/// Result of finishing or interrupting a scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanFinish {
    pub scan_id: u64,
    pub source_id: u64,
    pub status: ScanStatus,
    pub files_seen: u64,
    pub files_marked_missing: u64,
    /// Number of files whose path was updated by a confirmed move.
    pub files_moved: u64,
    /// True when an empty completed scan was not allowed to mark files missing.
    pub empty_scan_skipped: bool,
}

/// Kind of non-video companion file stored for a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttachmentKind {
    Subtitle,
    Nfo,
    Image,
}

impl AttachmentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AttachmentKind::Subtitle => "subtitle",
            AttachmentKind::Nfo => "nfo",
            AttachmentKind::Image => "image",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "subtitle" => Some(AttachmentKind::Subtitle),
            "nfo" => Some(AttachmentKind::Nfo),
            "image" => Some(AttachmentKind::Image),
            _ => None,
        }
    }
}

/// One companion file inside a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderAttachment {
    pub name: String,
    pub kind: AttachmentKind,
    pub size_bytes: u64,
    pub modified_at_epoch_sec: Option<i64>,
    pub etag: Option<String>,
}

/// Playback threshold shared by per-file state, aggregates and views.
pub const IN_PROGRESS_MIN_POSITION_MS: u64 = 60_000;
/// Percentage of the duration at which an item counts as watched.
pub const WATCHED_PERCENT: u64 = 90;

/// Playback state stored for one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayState {
    pub file_id: u64,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub watched: bool,
    pub last_played_at_epoch_sec: Option<i64>,
    pub updated_at_epoch_sec: i64,
    /// The other device this state came from; `None` once it changes here.
    pub from_device: Option<PlayedOn>,
}

/// Another device of the user's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayedOn {
    pub name: String,
    pub model: String,
}

impl PlayState {
    /// Playback completion ratio in [0.0, 1.0].
    pub fn ratio(&self) -> f64 {
        if self.duration_ms == 0 {
            0.0
        } else {
            (self.position_ms as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
        }
    }

    /// True when the position is at least 60 seconds and below 90% of duration.
    pub fn in_progress(&self) -> bool {
        is_in_progress(self.position_ms, self.duration_ms)
    }

    /// True when explicitly watched or at least 90% complete.
    pub fn is_effectively_watched(&self) -> bool {
        self.watched || is_effectively_watched(self.position_ms, self.duration_ms)
    }
}

/// Previous playback state of one file before a watch-mark operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedFileState {
    pub file_id: u64,
    pub state: Option<PlayState>,
}

/// Undo record returned by watched-marking methods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WatchedChange {
    pub previous: Vec<WatchedFileState>,
}

/// How a folder rule decides the media kind inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FolderKind {
    #[default]
    Auto,
    Movie,
    Show,
}

impl FolderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FolderKind::Auto => "auto",
            FolderKind::Movie => "movie",
            FolderKind::Show => "show",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(FolderKind::Auto),
            "movie" => Some(FolderKind::Movie),
            "show" => Some(FolderKind::Show),
            _ => None,
        }
    }
}

/// One folder inclusion rule of a source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryFolderRule {
    pub path: String,
    pub included: bool,
    pub kind: FolderKind,
}

/// One folder pinned to the sidebar for a source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedFolder {
    pub source_id: u64,
    pub path: String,
    pub sort_order: i64,
}

/// Aggregated playback progress for a movie or episode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemProgress {
    /// Most recently played file.
    pub file_id: u64,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub watched: bool,
    pub last_played_at_epoch_sec: Option<i64>,
}

impl ItemProgress {
    /// Playback completion ratio in [0.0, 1.0].
    pub fn ratio(&self) -> f64 {
        if self.duration_ms == 0 {
            0.0
        } else {
            (self.position_ms as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
        }
    }

    /// True when the position is at least 60 seconds and below 90% of duration.
    pub fn in_progress(&self) -> bool {
        is_in_progress(self.position_ms, self.duration_ms)
    }
}

/// True when the position is at least 60 seconds and below 90% of duration.
pub fn is_in_progress(position_ms: u64, duration_ms: u64) -> bool {
    position_ms >= IN_PROGRESS_MIN_POSITION_MS
        && (duration_ms == 0
            || position_ms.saturating_mul(100) < duration_ms.saturating_mul(WATCHED_PERCENT))
}

/// True when the position is at least 90% of the duration.
pub fn is_effectively_watched(position_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0
        && position_ms.saturating_mul(100) >= duration_ms.saturating_mul(WATCHED_PERCENT)
}

/// Resume position resolved across files sharing the same ownership.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumePosition {
    pub position_ms: u64,
    pub from_file_id: u64,
}

/// How a link or match was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchOrigin {
    Auto,
    Manual,
}

/// Outcome of writing a match or linking files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchOutcome<T> {
    pub item: Option<T>,
    pub linked: Vec<u64>,
    pub skipped: Vec<u64>,
}

/// Target ownership for a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileTarget {
    None,
    Movie(u64),
    Episodes(Vec<u64>),
}

/// One file entry passed to show matching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowFile {
    pub file_id: u64,
    pub season_number: u32,
    pub episode_numbers: Vec<u32>,
}

/// A movie stored in the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Movie {
    pub id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub sort_title: String,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub runtime_ms: Option<u64>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    pub match_status: MatchStatus,
    pub added_at_epoch_sec: i64,
    pub needs_completion: bool,
}

/// A show stored in the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Show {
    pub id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub sort_title: String,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    pub match_status: MatchStatus,
    pub added_at_epoch_sec: i64,
    pub needs_completion: bool,
}

/// A season belonging to a show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Season {
    pub id: u64,
    pub show_id: u64,
    pub season_number: u32,
    pub title: Option<String>,
    pub overview: Option<String>,
}

/// An episode belonging to a show and season.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    pub id: u64,
    pub show_id: u64,
    pub season_id: u64,
    pub season_number: u32,
    pub episode_number: u32,
    pub title: String,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub runtime_ms: Option<u64>,
    pub rating: Option<f64>,
    pub tmdb_id: Option<u64>,
    pub match_status: MatchStatus,
    pub added_at_epoch_sec: i64,
}

/// Reference to one selected cached image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtRef {
    pub image_id: u64,
    pub local_path: Option<String>,
    pub remote_url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// A person referenced by cast or crew credits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: u64,
    pub name: String,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    pub avatar: Option<ArtRef>,
}

/// Input for adding or updating a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonInput {
    pub name: String,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
}

/// Input for one cast or crew credit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditInput {
    pub name: String,
    pub tmdb_id: Option<u64>,
    /// For example `cast` or `crew`.
    pub role: String,
    pub department: Option<String>,
    pub character: Option<String>,
    pub order: i64,
}

/// A cast or crew credit with resolved person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credit {
    pub person: Person,
    pub avatar: Option<ArtRef>,
    pub role: String,
    pub department: Option<String>,
    pub character: Option<String>,
    pub order: i64,
}

/// Kind of cached image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImageKind {
    Poster,
    Backdrop,
    Still,
    Logo,
    Avatar,
    /// A user-created frame captured while playback was paused.
    PauseFrame,
}

/// Owner of an image or credit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaRef {
    Movie(u64),
    Show(u64),
    Season(u64),
    Episode(u64),
    Person(u64),
    File(u64),
}

impl MediaRef {
    pub fn owner_type(self) -> &'static str {
        match self {
            MediaRef::Movie(_) => "movie",
            MediaRef::Show(_) => "show",
            MediaRef::Season(_) => "season",
            MediaRef::Episode(_) => "episode",
            MediaRef::Person(_) => "person",
            MediaRef::File(_) => "file",
        }
    }

    pub fn owner_id(self) -> u64 {
        match self {
            MediaRef::Movie(id)
            | MediaRef::Show(id)
            | MediaRef::Season(id)
            | MediaRef::Episode(id)
            | MediaRef::Person(id)
            | MediaRef::File(id) => id,
        }
    }
}

/// Input for writing an image cache entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInput {
    pub kind: ImageKind,
    pub remote_url: Option<String>,
    pub local_path: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size_bytes: u64,
    pub last_used_at_epoch_sec: Option<i64>,
}

/// A cached image entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRecord {
    pub id: u64,
    pub owner: MediaRef,
    pub kind: ImageKind,
    pub remote_url: Option<String>,
    pub local_path: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size_bytes: u64,
    pub last_used_at_epoch_sec: i64,
    pub user_generated: bool,
    pub created_at_epoch_sec: i64,
    /// Set for an image found beside the media files of a source.
    pub sidecar: Option<SidecarFile>,
    /// Largest requested width the cached file is good for; `u32::MAX` when
    /// nothing bigger can be had.
    pub covers_width: Option<u32>,
}

/// An image file in a source, identified well enough to notice a replacement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarFile {
    pub source_id: u64,
    /// Path inside the source, with `/` separators.
    pub path: String,
    pub size_bytes: u64,
    pub modified_at_epoch_sec: Option<i64>,
    pub etag: Option<String>,
}

/// A local image that belongs to a library item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarImage {
    pub owner: MediaRef,
    pub kind: ImageKind,
    pub path: String,
    pub size_bytes: u64,
    pub modified_at_epoch_sec: Option<i64>,
    pub etag: Option<String>,
    /// Order among the local images of one owner and kind, best first.
    pub rank: u32,
}

/// A library video of a source, as local artwork discovery needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkVideo {
    pub folder: String,
    pub name: String,
    pub movie_id: Option<u64>,
    pub episodes: Vec<ArtworkEpisode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtworkEpisode {
    pub episode_id: u64,
    pub season_id: u64,
    pub season_number: u32,
    pub show_id: u64,
}

/// Result of an LRU image cache eviction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvictionResult {
    pub evicted: Vec<ImageRecord>,
    pub evicted_bytes: u64,
    pub remaining_bytes: u64,
}

/// Scraped movie metadata to write into the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovieScrape {
    pub title: String,
    pub original_title: Option<String>,
    pub sort_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub runtime_ms: Option<u64>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    pub people: Vec<CreditInput>,
    pub images: Vec<ImageInput>,
}

/// Scraped show metadata to write into the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShowScrape {
    pub title: String,
    pub original_title: Option<String>,
    pub sort_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    pub people: Vec<CreditInput>,
    pub images: Vec<ImageInput>,
}

/// Scraped season metadata to write into the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonScrape {
    pub season_number: u32,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub images: Vec<ImageInput>,
}

/// Scraped episode metadata to write into the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeScrape {
    pub episode_number: u32,
    pub title: String,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub runtime_ms: Option<u64>,
    pub rating: Option<f64>,
    pub tmdb_id: Option<u64>,
    pub people: Vec<CreditInput>,
    pub images: Vec<ImageInput>,
}

/// Complete information about one library file for file-detail views.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileDetail {
    pub file: LibraryFile,
    pub source_name: String,
    pub source_available: bool,
    pub available: bool,
    pub file_name: String,
    pub folder: String,
    pub resolution: Option<ResolutionBucket>,
    pub has_atmos: bool,
    pub bit_rate_bps: Option<u64>,
    pub tracks: Vec<FileTrack>,
    pub badges: Vec<QualityBadge>,
}

/// One available file version of a movie.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovieVersion {
    pub file: LibraryFile,
    /// Disc/part number when a movie file is one part of a multipart version.
    pub part: Option<u32>,
    pub source_name: String,
    pub source_available: bool,
    pub available: bool,
    pub manual_link: bool,
    pub resume_position_ms: Option<u64>,
    pub file_name: String,
    pub folder: String,
    pub resolution: Option<ResolutionBucket>,
    pub has_atmos: bool,
    pub bit_rate_bps: Option<u64>,
    pub tracks: Vec<FileTrack>,
    pub badges: Vec<QualityBadge>,
}

/// Kind of playback action chosen for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayActionKind {
    Play,
    Resume,
    Replay,
}

/// How to start playback for a selected file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayAction {
    pub kind: PlayActionKind,
    pub file_id: u64,
    pub start_ms: u64,
    pub available: bool,
}

/// Next episode to play for a show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextUp {
    pub season_id: u64,
    pub episode_id: u64,
    pub season_number: u32,
    pub episode_number: u32,
    pub action: PlayAction,
}

/// Detailed view of a movie.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovieDetail {
    pub movie: Movie,
    pub versions: Vec<MovieVersion>,
    pub people: Vec<Credit>,
    pub progress: Option<ItemProgress>,
    pub poster: Option<ArtRef>,
    pub backdrop: Option<ArtRef>,
    pub logo: Option<ArtRef>,
    pub default_file_id: Option<u64>,
    pub action: Option<PlayAction>,
}

/// An episode with its progress in a show detail view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeWithProgress {
    pub episode: Episode,
    pub progress: Option<ItemProgress>,
    pub available: bool,
    pub file_id: Option<u64>,
    pub file_name: Option<String>,
    pub folder: Option<String>,
    pub source_name: Option<String>,
    pub source_available: bool,
    pub duration_ms: Option<u64>,
    pub still: Option<ArtRef>,
    /// Of the file in `file_id`, like the fields below. Its tracks are read
    /// on their own, by file.
    pub source_id: Option<u64>,
    pub locator: Option<String>,
    pub size_bytes: Option<u64>,
    pub resolution: Option<ResolutionBucket>,
    pub hdr_format: Option<HdrFormat>,
    pub has_atmos: bool,
    pub bit_rate_bps: Option<u64>,
    pub badges: Vec<QualityBadge>,
}

/// A season with episodes in a show detail view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeasonDetail {
    pub season: Season,
    pub episodes: Vec<EpisodeWithProgress>,
    pub episode_count: u32,
    pub watched_count: u32,
    pub current_episode_number: Option<u32>,
    pub poster: Option<ArtRef>,
}

/// Detailed view of a show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShowDetail {
    pub show: Show,
    pub seasons: Vec<SeasonDetail>,
    pub people: Vec<Credit>,
    pub poster: Option<ArtRef>,
    pub backdrop: Option<ArtRef>,
    pub logo: Option<ArtRef>,
    pub next_up: Option<NextUp>,
    /// Of the file the main button plays; without one, of the show's best file.
    pub badges: Vec<QualityBadge>,
}

/// Previous and next episodes relative to an episode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdjacentEpisodes {
    pub previous: Option<Episode>,
    pub next: Option<Episode>,
    pub previous_available: Option<bool>,
    pub next_available: Option<bool>,
}

/// A home screen continue-watching entry.
///
/// `movie` is set for movies. `show` and `episode` are set for episodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContinueWatchingItem {
    pub movie: Option<Movie>,
    pub show: Option<Show>,
    pub episode: Option<Episode>,
    pub file: Option<LibraryFile>,
    pub file_id: u64,
    pub available: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub last_activity_at_epoch_sec: i64,
    /// The other device the title was last played on, when that was not here.
    pub from_device: Option<PlayedOn>,
    pub poster: Option<ArtRef>,
    pub backdrop: Option<ArtRef>,
    pub logo: Option<ArtRef>,
    pub still: Option<ArtRef>,
    pub pause_frame: Option<ArtRef>,
    pub action: PlayAction,
    /// Season of the episode finished just before this one, set when this
    /// one has not been started.
    pub previous_season_number: Option<u32>,
    /// Number of that episode within its season.
    pub previous_episode_number: Option<u32>,
}

/// Top-level media type shown in the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaType {
    Movie,
    Show,
}

/// Resolution bucket used by the library filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResolutionBucket {
    Sd,
    Hd720,
    FullHd1080,
    Qhd1440,
    Uhd4k,
}

impl ResolutionBucket {
    /// Stable value used by facet counts and UI filters.
    pub fn as_str(self) -> &'static str {
        match self {
            ResolutionBucket::Sd => "sd",
            ResolutionBucket::Hd720 => "720p",
            ResolutionBucket::FullHd1080 => "1080p",
            ResolutionBucket::Qhd1440 => "1440p",
            ResolutionBucket::Uhd4k => "4k",
        }
    }

    pub fn from_facet_value(value: &str) -> Option<Self> {
        match value {
            "sd" => Some(ResolutionBucket::Sd),
            "720p" => Some(ResolutionBucket::Hd720),
            "1080p" => Some(ResolutionBucket::FullHd1080),
            "1440p" => Some(ResolutionBucket::Qhd1440),
            "4k" => Some(ResolutionBucket::Uhd4k),
            _ => None,
        }
    }
}

pub const RESOLUTION_4K_MIN_LONG: u32 = 3800;
pub const RESOLUTION_4K_MIN_SHORT: u32 = 2100;
pub const RESOLUTION_1440_MIN_LONG: u32 = 2500;
pub const RESOLUTION_1440_MIN_SHORT: u32 = 1400;
pub const RESOLUTION_1080_MIN_LONG: u32 = 1900;
pub const RESOLUTION_1080_MIN_SHORT: u32 = 1000;
pub const RESOLUTION_720_MIN_LONG: u32 = 1200;
pub const RESOLUTION_720_MIN_SHORT: u32 = 700;

/// Classifies the longer and shorter side against the shared thresholds, so a
/// picture stored upright lands in the same bucket. Either dimension missing
/// (or zero) means the resolution is unknown. 8K counts as 4K here.
pub fn resolution_bucket(width: Option<u32>, height: Option<u32>) -> Option<ResolutionBucket> {
    let (width, height) = (width?, height?);
    if width == 0 || height == 0 {
        return None;
    }
    let (long, short) = (width.max(height), width.min(height));
    if long >= RESOLUTION_4K_MIN_LONG || short >= RESOLUTION_4K_MIN_SHORT {
        Some(ResolutionBucket::Uhd4k)
    } else if long >= RESOLUTION_1440_MIN_LONG || short >= RESOLUTION_1440_MIN_SHORT {
        Some(ResolutionBucket::Qhd1440)
    } else if long >= RESOLUTION_1080_MIN_LONG || short >= RESOLUTION_1080_MIN_SHORT {
        Some(ResolutionBucket::FullHd1080)
    } else if long >= RESOLUTION_720_MIN_LONG || short >= RESOLUTION_720_MIN_SHORT {
        Some(ResolutionBucket::Hd720)
    } else {
        Some(ResolutionBucket::Sd)
    }
}

/// A library card returned by list queries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryItem {
    pub media_type: MediaType,
    pub id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub added_at_epoch_sec: i64,
    pub watched: bool,
    pub last_played_at_epoch_sec: Option<i64>,
    pub available: bool,
    /// Alphabetical jump index: `A`-`Z`, or `#` for non-letter sort keys.
    pub index_letter: String,
    pub poster: Option<ArtRef>,
    /// Playback percentage while an item is in progress.
    pub progress_percent: Option<u8>,
    /// Number of regular seasons (season 0 excluded) for shows.
    pub season_count: Option<u32>,
    /// Number of regular episodes with files that are not watched yet.
    pub unwatched_episodes: Option<u32>,
    /// Filled only when the query asks for poster badges.
    pub badges: Vec<QualityBadge>,
}

/// Filters for library browsing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LibraryFilter {
    pub media_type: Option<MediaType>,
    pub source_id: Option<u64>,
    pub watched: Option<bool>,
    pub genre: Option<String>,
    pub year_min: Option<u16>,
    pub year_max: Option<u16>,
    pub resolution: Option<ResolutionBucket>,
    pub hdr_format: Option<HdrFormat>,
    pub keyword: Option<String>,
    /// Movies, shows or animation; `None` is everything.
    pub category: Option<LibraryCategory>,
    /// Added more than this many days ago and never opened.
    pub long_unwatched_days: Option<u32>,
    /// Has a file in any HDR format.
    pub any_hdr: bool,
}

/// Sort field for library browsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibrarySort {
    AddedAt,
    Title,
    Year,
    Rating,
    LastPlayed,
}

/// Sort direction for library browsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortDirection {
    Asc,
    Desc,
}

/// Query for a page of library items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryQuery {
    pub filter: LibraryFilter,
    pub sort: LibrarySort,
    pub direction: SortDirection,
    pub limit: usize,
    pub offset: usize,
    /// Put 8K, 4K and dynamic range badges on each card.
    pub poster_badges: bool,
}

impl Default for LibraryQuery {
    fn default() -> Self {
        Self {
            filter: LibraryFilter::default(),
            sort: LibrarySort::AddedAt,
            direction: SortDirection::Desc,
            limit: 50,
            offset: 0,
            poster_badges: false,
        }
    }
}

/// One page of library items with the total number of matches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryPage {
    pub items: Vec<LibraryItem>,
    pub total: u64,
    /// Monotonic library write revision read in the same snapshot as the page.
    pub revision: u64,
}

/// A known file directly inside a browsed folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderFile {
    pub file_id: u64,
    pub locator: String,
    pub movie_id: Option<u64>,
    pub movie_title: Option<String>,
    pub episode_id: Option<u64>,
    pub episode_title: Option<String>,
    pub progress: Option<PlayState>,
    pub watched: bool,
    /// Media duration when known from probing or playback state.
    pub duration_ms: Option<u64>,
    /// What the file header said; `None` until it has been read.
    pub quality: Option<QualityFacts>,
}

/// A single facet value and its item count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FacetCount {
    pub value: String,
    pub count: u64,
}

/// A source facet and its item count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFacet {
    pub source_id: u64,
    pub name: String,
    pub count: u64,
}

/// Counts for every library filter dimension.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LibraryFacets {
    pub types: Vec<FacetCount>,
    pub sources: Vec<SourceFacet>,
    pub watched: Vec<FacetCount>,
    pub genres: Vec<FacetCount>,
    pub years: Vec<FacetCount>,
    pub resolutions: Vec<FacetCount>,
    pub hdr_formats: Vec<FacetCount>,
}

/// The folder the user is looking at, so that matches inside it come first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchScope {
    pub source_id: u64,
    /// Path relative to the source root; empty means the root.
    pub folder: String,
}

/// One search request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    pub scope: Option<SearchScope>,
    /// Most results in each group.
    pub limit: usize,
}

/// One group of results, best first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchGroup<T> {
    pub items: Vec<T>,
    /// More results exist than the limit allowed.
    pub has_more: bool,
}

impl<T> Default for SearchGroup<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            has_more: false,
        }
    }
}

/// How far a movie or episode has been played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchProgress {
    pub position_ms: u64,
    pub duration_ms: u64,
}

/// A movie or show in search results or in a person's works.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMedia {
    pub media_type: MediaType,
    pub id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    /// The first two genres.
    pub genres: Vec<String>,
    pub poster: Option<ArtRef>,
    /// Movies only.
    pub progress: Option<SearchProgress>,
    /// Shows only: the episode to watch next.
    pub next_up: Option<NextUp>,
    pub watched: bool,
    /// The source of a file that would play is online.
    pub available: bool,
    /// The actor this item matched through, when no title matched.
    pub matched_person: Option<String>,
}

/// One episode in search results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchEpisode {
    pub episode_id: u64,
    pub show_id: u64,
    pub show_title: String,
    pub season_number: u32,
    pub episode_number: u32,
    pub title: String,
    pub still: Option<ArtRef>,
    /// The file that would play.
    pub file_id: u64,
    pub progress: Option<SearchProgress>,
    pub watched: bool,
    pub available: bool,
}

/// What a file has been recognised as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchFileOwner {
    Movie {
        movie_id: u64,
        title: String,
    },
    Episode {
        episode_id: u64,
        show_id: u64,
        show_title: String,
        season_number: u32,
        episode_number: u32,
        title: String,
    },
}

/// A folder or video file whose name matched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchFile {
    /// Where to open a media server file, whose `path` is only its name.
    #[serde(default)]
    pub open_path: Option<String>,
    pub source_id: u64,
    pub source_name: String,
    /// Path relative to the source root, including the name.
    pub path: String,
    /// Known to the library database, so it can be played by id.
    pub file_id: Option<u64>,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub owner: Option<SearchFileOwner>,
    /// The source is online.
    pub available: bool,
}

/// A person with at least one visible work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPerson {
    pub id: u64,
    pub name: String,
    pub avatar: Option<ArtRef>,
    /// Visible movies and shows the person is credited in.
    pub work_count: u32,
}

/// Everything one query found, in the groups the search page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResults {
    /// Matches inside the current folder.
    pub here: SearchGroup<SearchFile>,
    /// The movie or show whose title matches best.
    pub best: Option<SearchMedia>,
    pub media: SearchGroup<SearchMedia>,
    pub episodes: SearchGroup<SearchEpisode>,
    pub files: SearchGroup<SearchFile>,
    pub people: SearchGroup<SearchPerson>,
}

/// One entry of a folder listing that was read while browsing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowsedEntry {
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

/// Media items that still need a manual or automatic match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnmatchedItems {
    pub movies: Vec<Movie>,
    pub shows: Vec<Show>,
    pub episodes: Vec<Episode>,
    pub files: Vec<LibraryFile>,
}

/// Who a review group is waiting for before it can be matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewTarget {
    Movie,
    Show,
    Unknown,
}

impl ReviewTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewTarget::Movie => "movie",
            ReviewTarget::Show => "show",
            ReviewTarget::Unknown => "unknown",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "movie" => Some(ReviewTarget::Movie),
            "show" => Some(ReviewTarget::Show),
            "unknown" => Some(ReviewTarget::Unknown),
            _ => None,
        }
    }
}

/// Why a group of files needs the user's attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewReason {
    Ambiguous,
    NotFound,
    Offline,
    NotConfigured,
    KeyRejected,
    EpisodeUnknown,
    NeedsConversion,
}

impl ReviewReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewReason::Ambiguous => "ambiguous",
            ReviewReason::NotFound => "not_found",
            ReviewReason::Offline => "offline",
            ReviewReason::NotConfigured => "not_configured",
            ReviewReason::KeyRejected => "key_rejected",
            ReviewReason::EpisodeUnknown => "episode_unknown",
            ReviewReason::NeedsConversion => "needs_conversion",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "ambiguous" => Some(ReviewReason::Ambiguous),
            "not_found" => Some(ReviewReason::NotFound),
            "offline" => Some(ReviewReason::Offline),
            "not_configured" => Some(ReviewReason::NotConfigured),
            "key_rejected" => Some(ReviewReason::KeyRejected),
            "episode_unknown" => Some(ReviewReason::EpisodeUnknown),
            "needs_conversion" => Some(ReviewReason::NeedsConversion),
            _ => None,
        }
    }
}

/// One candidate stored for a review group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewCandidate {
    pub target: ReviewTarget,
    pub tmdb_id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    /// Regular/special season number and episode count pairs for shows.
    pub seasons: Vec<(u32, u32)>,
    /// Match reasons as JSON text for diagnostics.
    pub reasons_json: String,
}

/// A group of files waiting for the user to confirm a match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewGroup {
    pub id: u64,
    pub source_id: u64,
    pub folder: String,
    pub target: ReviewTarget,
    pub title: String,
    pub year: Option<u16>,
    pub reason: ReviewReason,
    pub muted: bool,
    /// Known show TMDB id when only the episode number is uncertain.
    pub known_show_tmdb_id: Option<u64>,
    pub query_key: String,
    pub last_attempt_at_epoch_sec: i64,
    pub file_ids: Vec<u64>,
    pub candidates: Vec<ReviewCandidate>,
}

/// Input for storing a review group and its candidates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewReviewGroup {
    pub source_id: u64,
    pub folder: String,
    pub target: ReviewTarget,
    pub title: String,
    pub year: Option<u16>,
    pub reason: ReviewReason,
    pub known_show_tmdb_id: Option<u64>,
    pub query_key: String,
    pub last_attempt_at_epoch_sec: i64,
    pub file_ids: Vec<u64>,
    pub candidates: Vec<ReviewCandidate>,
}

/// Link information already stored for a file, used when new files follow it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileLinkInfo {
    pub file_id: u64,
    pub match_state: FileMatchState,
    pub movie_id: Option<u64>,
    pub movie_tmdb_id: Option<u64>,
    pub show_ids: Vec<u64>,
    pub episodes: Vec<LinkedEpisode>,
}

/// One episode linked to a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedEpisode {
    pub episode_id: u64,
    pub show_id: u64,
    pub show_tmdb_id: Option<u64>,
    pub season_number: u32,
    pub episode_number: u32,
}

/// Source-level update returned by a review group replacement.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewReplaceResult {
    pub groups_saved: u64,
    pub files_in_review: u64,
}
