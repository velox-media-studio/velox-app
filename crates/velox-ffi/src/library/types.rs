//! Plain data records and enums exposed to Swift and Kotlin.

use super::FfiLibraryCategory;
use velox_model::library as model;
use velox_model::{HdrFormat, TrackPreference};

/// How a media source is accessed.
use crate::quality::{ffi_badges, FfiQualityBadge};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSourceKind {
    Local,
    Smb,
    Webdav,
    Jellyfin,
    Emby,
    Plex,
}

impl From<model::SourceKind> for FfiSourceKind {
    fn from(value: model::SourceKind) -> Self {
        match value {
            model::SourceKind::Local => FfiSourceKind::Local,
            model::SourceKind::Smb => FfiSourceKind::Smb,
            model::SourceKind::Webdav => FfiSourceKind::Webdav,
            model::SourceKind::Jellyfin => FfiSourceKind::Jellyfin,
            model::SourceKind::Emby => FfiSourceKind::Emby,
            model::SourceKind::Plex => FfiSourceKind::Plex,
        }
    }
}

impl From<FfiSourceKind> for model::SourceKind {
    fn from(value: FfiSourceKind) -> Self {
        match value {
            FfiSourceKind::Local => model::SourceKind::Local,
            FfiSourceKind::Smb => model::SourceKind::Smb,
            FfiSourceKind::Webdav => model::SourceKind::Webdav,
            FfiSourceKind::Jellyfin => model::SourceKind::Jellyfin,
            FfiSourceKind::Emby => model::SourceKind::Emby,
            FfiSourceKind::Plex => model::SourceKind::Plex,
        }
    }
}

/// Outcome of the last scan of a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScanStatus {
    Completed,
    Interrupted,
    Failed,
}

impl From<model::ScanStatus> for FfiScanStatus {
    fn from(value: model::ScanStatus) -> Self {
        match value {
            model::ScanStatus::Completed => FfiScanStatus::Completed,
            model::ScanStatus::Interrupted => FfiScanStatus::Interrupted,
            model::ScanStatus::Failed => FfiScanStatus::Failed,
        }
    }
}

/// How a media entry was matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMatchStatus {
    Auto,
    Manual,
    Unmatched,
}

impl From<model::MatchStatus> for FfiMatchStatus {
    fn from(value: model::MatchStatus) -> Self {
        match value {
            model::MatchStatus::Auto => FfiMatchStatus::Auto,
            model::MatchStatus::Manual => FfiMatchStatus::Manual,
            model::MatchStatus::Unmatched => FfiMatchStatus::Unmatched,
        }
    }
}

/// HDR format of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHdrFormat {
    Sdr,
    Hdr10,
    Hdr10Plus,
    Hlg,
    DolbyVision,
}

impl From<HdrFormat> for FfiHdrFormat {
    fn from(value: HdrFormat) -> Self {
        match value {
            HdrFormat::Sdr => FfiHdrFormat::Sdr,
            HdrFormat::Hdr10 => FfiHdrFormat::Hdr10,
            HdrFormat::Hdr10Plus => FfiHdrFormat::Hdr10Plus,
            HdrFormat::Hlg => FfiHdrFormat::Hlg,
            HdrFormat::DolbyVision => FfiHdrFormat::DolbyVision,
        }
    }
}

impl From<FfiHdrFormat> for HdrFormat {
    fn from(value: FfiHdrFormat) -> Self {
        match value {
            FfiHdrFormat::Sdr => HdrFormat::Sdr,
            FfiHdrFormat::Hdr10 => HdrFormat::Hdr10,
            FfiHdrFormat::Hdr10Plus => HdrFormat::Hdr10Plus,
            FfiHdrFormat::Hlg => HdrFormat::Hlg,
            FfiHdrFormat::DolbyVision => HdrFormat::DolbyVision,
        }
    }
}

/// Top-level media type in the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMediaType {
    Movie,
    Show,
}

impl From<model::MediaType> for FfiMediaType {
    fn from(value: model::MediaType) -> Self {
        match value {
            model::MediaType::Movie => FfiMediaType::Movie,
            model::MediaType::Show => FfiMediaType::Show,
        }
    }
}

impl From<FfiMediaType> for model::MediaType {
    fn from(value: FfiMediaType) -> Self {
        match value {
            FfiMediaType::Movie => model::MediaType::Movie,
            FfiMediaType::Show => model::MediaType::Show,
        }
    }
}

/// Kind of cached image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiImageKind {
    Poster,
    Backdrop,
    Still,
    Logo,
    Avatar,
    PauseFrame,
}

impl From<model::ImageKind> for FfiImageKind {
    fn from(value: model::ImageKind) -> Self {
        match value {
            model::ImageKind::Poster => FfiImageKind::Poster,
            model::ImageKind::Backdrop => FfiImageKind::Backdrop,
            model::ImageKind::Still => FfiImageKind::Still,
            model::ImageKind::Logo => FfiImageKind::Logo,
            model::ImageKind::Avatar => FfiImageKind::Avatar,
            model::ImageKind::PauseFrame => FfiImageKind::PauseFrame,
        }
    }
}

/// Owner of an image record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMediaRef {
    Movie(u64),
    Show(u64),
    Season(u64),
    Episode(u64),
    Person(u64),
    File(u64),
}

impl From<model::MediaRef> for FfiMediaRef {
    fn from(value: model::MediaRef) -> Self {
        match value {
            model::MediaRef::Movie(id) => FfiMediaRef::Movie(id),
            model::MediaRef::Show(id) => FfiMediaRef::Show(id),
            model::MediaRef::Season(id) => FfiMediaRef::Season(id),
            model::MediaRef::Episode(id) => FfiMediaRef::Episode(id),
            model::MediaRef::Person(id) => FfiMediaRef::Person(id),
            model::MediaRef::File(id) => FfiMediaRef::File(id),
        }
    }
}

/// Resolution bucket used by filters and quality sorting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiResolutionBucket {
    Sd,
    Hd720,
    FullHd1080,
    Qhd1440,
    Uhd4k,
}

impl From<model::ResolutionBucket> for FfiResolutionBucket {
    fn from(value: model::ResolutionBucket) -> Self {
        match value {
            model::ResolutionBucket::Sd => FfiResolutionBucket::Sd,
            model::ResolutionBucket::Hd720 => FfiResolutionBucket::Hd720,
            model::ResolutionBucket::FullHd1080 => FfiResolutionBucket::FullHd1080,
            model::ResolutionBucket::Qhd1440 => FfiResolutionBucket::Qhd1440,
            model::ResolutionBucket::Uhd4k => FfiResolutionBucket::Uhd4k,
        }
    }
}

impl From<FfiResolutionBucket> for model::ResolutionBucket {
    fn from(value: FfiResolutionBucket) -> Self {
        match value {
            FfiResolutionBucket::Sd => model::ResolutionBucket::Sd,
            FfiResolutionBucket::Hd720 => model::ResolutionBucket::Hd720,
            FfiResolutionBucket::FullHd1080 => model::ResolutionBucket::FullHd1080,
            FfiResolutionBucket::Qhd1440 => model::ResolutionBucket::Qhd1440,
            FfiResolutionBucket::Uhd4k => model::ResolutionBucket::Uhd4k,
        }
    }
}

/// Library page sort field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLibrarySort {
    AddedAt,
    Title,
    Year,
    Rating,
    LastPlayed,
}

impl From<FfiLibrarySort> for model::LibrarySort {
    fn from(value: FfiLibrarySort) -> Self {
        match value {
            FfiLibrarySort::AddedAt => model::LibrarySort::AddedAt,
            FfiLibrarySort::Title => model::LibrarySort::Title,
            FfiLibrarySort::Year => model::LibrarySort::Year,
            FfiLibrarySort::Rating => model::LibrarySort::Rating,
            FfiLibrarySort::LastPlayed => model::LibrarySort::LastPlayed,
        }
    }
}

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSortDirection {
    Asc,
    Desc,
}

impl From<FfiSortDirection> for model::SortDirection {
    fn from(value: FfiSortDirection) -> Self {
        match value {
            FfiSortDirection::Asc => model::SortDirection::Asc,
            FfiSortDirection::Desc => model::SortDirection::Desc,
        }
    }
}

/// Playback action kind shown on a detail screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlayActionKind {
    Play,
    Resume,
    Replay,
}

impl From<model::PlayActionKind> for FfiPlayActionKind {
    fn from(value: model::PlayActionKind) -> Self {
        match value {
            model::PlayActionKind::Play => FfiPlayActionKind::Play,
            model::PlayActionKind::Resume => FfiPlayActionKind::Resume,
            model::PlayActionKind::Replay => FfiPlayActionKind::Replay,
        }
    }
}

/// Folder inclusion rule media kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFolderKind {
    Auto,
    Movie,
    Show,
}

impl From<model::FolderKind> for FfiFolderKind {
    fn from(value: model::FolderKind) -> Self {
        match value {
            model::FolderKind::Auto => FfiFolderKind::Auto,
            model::FolderKind::Movie => FfiFolderKind::Movie,
            model::FolderKind::Show => FfiFolderKind::Show,
        }
    }
}

impl From<FfiFolderKind> for model::FolderKind {
    fn from(value: FfiFolderKind) -> Self {
        match value {
            FfiFolderKind::Auto => model::FolderKind::Auto,
            FfiFolderKind::Movie => model::FolderKind::Movie,
            FfiFolderKind::Show => model::FolderKind::Show,
        }
    }
}

/// How a file's automatic matching is handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFileMatchState {
    Pending,
    Auto,
    Manual,
    Ignored,
}

impl From<model::FileMatchState> for FfiFileMatchState {
    fn from(value: model::FileMatchState) -> Self {
        match value {
            model::FileMatchState::Pending => FfiFileMatchState::Pending,
            model::FileMatchState::Auto => FfiFileMatchState::Auto,
            model::FileMatchState::Manual => FfiFileMatchState::Manual,
            model::FileMatchState::Ignored => FfiFileMatchState::Ignored,
        }
    }
}

/// Kind of stream track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTrackKind {
    Video,
    Audio,
    Subtitle,
}

impl From<model::TrackKind> for FfiTrackKind {
    fn from(value: model::TrackKind) -> Self {
        match value {
            model::TrackKind::Video => FfiTrackKind::Video,
            model::TrackKind::Audio => FfiTrackKind::Audio,
            model::TrackKind::Subtitle => FfiTrackKind::Subtitle,
        }
    }
}

/// Reference to one cached or remote artwork image.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiArtRef {
    pub image_id: u64,
    pub local_path: Option<String>,
    pub remote_url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl From<model::ArtRef> for FfiArtRef {
    fn from(value: model::ArtRef) -> Self {
        Self {
            image_id: value.image_id,
            local_path: value.local_path,
            remote_url: value.remote_url,
            width: value.width,
            height: value.height,
        }
    }
}

/// Technical metadata probed from a media file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFileMetadata {
    pub size_bytes: u64,
    pub modified_at_epoch_sec: Option<i64>,
    pub etag: Option<String>,
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub hdr_format: Option<FfiHdrFormat>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
}

impl From<model::FileMetadata> for FfiFileMetadata {
    fn from(value: model::FileMetadata) -> Self {
        Self {
            size_bytes: value.size_bytes,
            modified_at_epoch_sec: value.modified_at_epoch_sec,
            etag: value.etag,
            duration_ms: value.duration_ms,
            width: value.width,
            height: value.height,
            video_codec: value.video_codec,
            hdr_format: value.hdr_format.map(Into::into),
            audio_codec: value.audio_codec,
            audio_channels: value.audio_channels,
        }
    }
}

/// A file known to the library.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLibraryFile {
    pub id: u64,
    pub source_id: u64,
    pub locator: String,
    pub folder: String,
    pub metadata: FfiFileMetadata,
    pub first_seen_at_epoch_sec: i64,
    pub missing_since_epoch_sec: Option<i64>,
    pub match_state: FfiFileMatchState,
    pub in_library: bool,
}

impl From<model::LibraryFile> for FfiLibraryFile {
    fn from(value: model::LibraryFile) -> Self {
        Self {
            id: value.id,
            source_id: value.source_id,
            locator: value.locator,
            folder: value.folder,
            metadata: value.metadata.into(),
            first_seen_at_epoch_sec: value.first_seen_at_epoch_sec,
            missing_since_epoch_sec: value.missing_since_epoch_sec,
            match_state: value.match_state.into(),
            in_library: value.in_library,
        }
    }
}

/// Result of removing a source.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemovedSource {
    pub credential_ref: Option<String>,
}

impl From<model::RemovedSource> for FfiRemovedSource {
    fn from(value: model::RemovedSource) -> Self {
        Self {
            credential_ref: value.credential_ref,
        }
    }
}

/// Cached image record, including user-created pause frames.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiImageRecord {
    pub id: u64,
    pub owner: FfiMediaRef,
    pub kind: FfiImageKind,
    pub remote_url: Option<String>,
    pub local_path: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size_bytes: u64,
    pub last_used_at_epoch_sec: i64,
    pub user_generated: bool,
    pub created_at_epoch_sec: i64,
}

impl From<model::ImageRecord> for FfiImageRecord {
    fn from(value: model::ImageRecord) -> Self {
        Self {
            id: value.id,
            owner: value.owner.into(),
            kind: value.kind.into(),
            remote_url: value.remote_url,
            local_path: value.local_path,
            width: value.width,
            height: value.height,
            size_bytes: value.size_bytes,
            last_used_at_epoch_sec: value.last_used_at_epoch_sec,
            user_generated: value.user_generated,
            created_at_epoch_sec: value.created_at_epoch_sec,
        }
    }
}

/// Playback state for one file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlayState {
    pub file_id: u64,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub watched: bool,
    pub last_played_at_epoch_sec: Option<i64>,
    pub updated_at_epoch_sec: i64,
}

impl From<model::PlayState> for FfiPlayState {
    fn from(value: model::PlayState) -> Self {
        Self {
            file_id: value.file_id,
            position_ms: value.position_ms,
            duration_ms: value.duration_ms,
            watched: value.watched,
            last_played_at_epoch_sec: value.last_played_at_epoch_sec,
            updated_at_epoch_sec: value.updated_at_epoch_sec,
        }
    }
}

impl From<FfiPlayState> for model::PlayState {
    fn from(value: FfiPlayState) -> Self {
        Self {
            file_id: value.file_id,
            position_ms: value.position_ms,
            duration_ms: value.duration_ms,
            watched: value.watched,
            last_played_at_epoch_sec: value.last_played_at_epoch_sec,
            updated_at_epoch_sec: value.updated_at_epoch_sec,
        }
    }
}

/// Aggregated playback progress for a movie or episode.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiItemProgress {
    pub file_id: u64,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub watched: bool,
    pub last_played_at_epoch_sec: Option<i64>,
}

impl From<model::ItemProgress> for FfiItemProgress {
    fn from(value: model::ItemProgress) -> Self {
        Self {
            file_id: value.file_id,
            position_ms: value.position_ms,
            duration_ms: value.duration_ms,
            watched: value.watched,
            last_played_at_epoch_sec: value.last_played_at_epoch_sec,
        }
    }
}

/// How to start playback for a selected file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlayAction {
    pub kind: FfiPlayActionKind,
    pub file_id: u64,
    pub start_ms: u64,
    pub available: bool,
}

impl From<model::PlayAction> for FfiPlayAction {
    fn from(value: model::PlayAction) -> Self {
        Self {
            kind: value.kind.into(),
            file_id: value.file_id,
            start_ms: value.start_ms,
            available: value.available,
        }
    }
}

/// A movie in the library.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiMovie {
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
    pub match_status: FfiMatchStatus,
    pub added_at_epoch_sec: i64,
}

impl From<model::Movie> for FfiMovie {
    fn from(value: model::Movie) -> Self {
        Self {
            id: value.id,
            title: value.title,
            original_title: value.original_title,
            sort_title: value.sort_title,
            year: value.year,
            overview: value.overview,
            runtime_ms: value.runtime_ms,
            rating: value.rating,
            genres: value.genres,
            tmdb_id: value.tmdb_id,
            imdb_id: value.imdb_id,
            match_status: value.match_status.into(),
            added_at_epoch_sec: value.added_at_epoch_sec,
        }
    }
}

/// A show in the library.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiShow {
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
    pub match_status: FfiMatchStatus,
    pub added_at_epoch_sec: i64,
}

impl From<model::Show> for FfiShow {
    fn from(value: model::Show) -> Self {
        Self {
            id: value.id,
            title: value.title,
            original_title: value.original_title,
            sort_title: value.sort_title,
            year: value.year,
            overview: value.overview,
            rating: value.rating,
            genres: value.genres,
            tmdb_id: value.tmdb_id,
            imdb_id: value.imdb_id,
            match_status: value.match_status.into(),
            added_at_epoch_sec: value.added_at_epoch_sec,
        }
    }
}

/// A season of a show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSeason {
    pub id: u64,
    pub show_id: u64,
    pub season_number: u32,
    pub title: Option<String>,
    pub overview: Option<String>,
}

impl From<model::Season> for FfiSeason {
    fn from(value: model::Season) -> Self {
        Self {
            id: value.id,
            show_id: value.show_id,
            season_number: value.season_number,
            title: value.title,
            overview: value.overview,
        }
    }
}

/// An episode of a show.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiEpisode {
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
    pub match_status: FfiMatchStatus,
    pub added_at_epoch_sec: i64,
}

impl From<model::Episode> for FfiEpisode {
    fn from(value: model::Episode) -> Self {
        Self {
            id: value.id,
            show_id: value.show_id,
            season_id: value.season_id,
            season_number: value.season_number,
            episode_number: value.episode_number,
            title: value.title,
            original_title: value.original_title,
            overview: value.overview,
            runtime_ms: value.runtime_ms,
            rating: value.rating,
            tmdb_id: value.tmdb_id,
            match_status: value.match_status.into(),
            added_at_epoch_sec: value.added_at_epoch_sec,
        }
    }
}

/// One stream reported by file probing.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFileTrack {
    pub kind: FfiTrackKind,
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

impl From<model::FileTrack> for FfiFileTrack {
    fn from(value: model::FileTrack) -> Self {
        Self {
            kind: value.kind.into(),
            order: value.order,
            stream_index: value.stream_index,
            language: value.language,
            title: value.title,
            codec: value.codec,
            profile: value.profile,
            channels: value.channels,
            is_default: value.is_default,
            is_forced: value.is_forced,
            is_external: value.is_external,
            external_path: value.external_path,
        }
    }
}

/// One file version of a movie.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiMovieVersion {
    pub file: FfiLibraryFile,
    pub part: Option<u32>,
    pub source_name: String,
    pub source_available: bool,
    pub available: bool,
    pub manual_link: bool,
    pub resume_position_ms: Option<u64>,
    pub file_name: String,
    pub folder: String,
    pub resolution: Option<FfiResolutionBucket>,
    pub has_atmos: bool,
    pub bit_rate_bps: Option<u64>,
    pub tracks: Vec<FfiFileTrack>,
    /// What to draw next to it, already in order.
    #[uniffi(default = [])]
    pub badges: Vec<FfiQualityBadge>,
}

impl From<model::MovieVersion> for FfiMovieVersion {
    fn from(value: model::MovieVersion) -> Self {
        Self {
            file: value.file.into(),
            part: value.part,
            source_name: value.source_name,
            source_available: value.source_available,
            available: value.available,
            manual_link: value.manual_link,
            resume_position_ms: value.resume_position_ms,
            file_name: value.file_name,
            folder: value.folder,
            resolution: value.resolution.map(Into::into),
            has_atmos: value.has_atmos,
            bit_rate_bps: value.bit_rate_bps,
            tracks: value.tracks.into_iter().map(Into::into).collect(),
            badges: ffi_badges(value.badges),
        }
    }
}

/// Complete information about one library file.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiFileDetail {
    pub file: FfiLibraryFile,
    pub source_name: String,
    pub source_available: bool,
    pub available: bool,
    pub file_name: String,
    pub folder: String,
    pub resolution: Option<FfiResolutionBucket>,
    pub has_atmos: bool,
    pub bit_rate_bps: Option<u64>,
    pub tracks: Vec<FfiFileTrack>,
    /// What to draw next to it, already in order.
    #[uniffi(default = [])]
    pub badges: Vec<FfiQualityBadge>,
}

impl From<model::FileDetail> for FfiFileDetail {
    fn from(value: model::FileDetail) -> Self {
        Self {
            file: value.file.into(),
            source_name: value.source_name,
            source_available: value.source_available,
            available: value.available,
            file_name: value.file_name,
            folder: value.folder,
            resolution: value.resolution.map(Into::into),
            has_atmos: value.has_atmos,
            bit_rate_bps: value.bit_rate_bps,
            tracks: value.tracks.into_iter().map(Into::into).collect(),
            badges: ffi_badges(value.badges),
        }
    }
}

/// A person referenced by credits.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPerson {
    pub id: u64,
    pub name: String,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    pub avatar: Option<FfiArtRef>,
}

impl From<model::Person> for FfiPerson {
    fn from(value: model::Person) -> Self {
        Self {
            id: value.id,
            name: value.name,
            tmdb_id: value.tmdb_id,
            imdb_id: value.imdb_id,
            avatar: value.avatar.map(Into::into),
        }
    }
}

/// A cast or crew credit.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCredit {
    pub person: FfiPerson,
    pub avatar: Option<FfiArtRef>,
    pub role: String,
    pub department: Option<String>,
    pub character: Option<String>,
    pub order: i64,
}

impl From<model::Credit> for FfiCredit {
    fn from(value: model::Credit) -> Self {
        Self {
            person: value.person.into(),
            avatar: value.avatar.map(Into::into),
            role: value.role,
            department: value.department,
            character: value.character,
            order: value.order,
        }
    }
}

/// Movie detail with versions, credits, artwork and action.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiMovieDetail {
    pub movie: FfiMovie,
    pub versions: Vec<FfiMovieVersion>,
    pub people: Vec<FfiCredit>,
    pub progress: Option<FfiItemProgress>,
    pub poster: Option<FfiArtRef>,
    pub backdrop: Option<FfiArtRef>,
    pub logo: Option<FfiArtRef>,
    pub default_file_id: Option<u64>,
    pub action: Option<FfiPlayAction>,
}

impl From<model::MovieDetail> for FfiMovieDetail {
    fn from(value: model::MovieDetail) -> Self {
        Self {
            movie: value.movie.into(),
            versions: value.versions.into_iter().map(Into::into).collect(),
            people: value.people.into_iter().map(Into::into).collect(),
            progress: value.progress.map(Into::into),
            poster: value.poster.map(Into::into),
            backdrop: value.backdrop.map(Into::into),
            logo: value.logo.map(Into::into),
            default_file_id: value.default_file_id,
            action: value.action.map(Into::into),
        }
    }
}

/// An episode with its progress and selected file info.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiEpisodeWithProgress {
    pub episode: FfiEpisode,
    pub progress: Option<FfiItemProgress>,
    pub available: bool,
    pub file_id: Option<u64>,
    pub file_name: Option<String>,
    pub folder: Option<String>,
    pub source_name: Option<String>,
    pub source_available: bool,
    pub duration_ms: Option<u64>,
    pub still: Option<FfiArtRef>,
    /// Of the file in `file_id`, like the fields below. Its tracks come from
    /// `get_file_detail`.
    pub source_id: Option<u64>,
    pub locator: Option<String>,
    pub size_bytes: Option<u64>,
    pub resolution: Option<FfiResolutionBucket>,
    pub hdr_format: Option<FfiHdrFormat>,
    pub has_atmos: bool,
    pub bit_rate_bps: Option<u64>,
    /// What to draw next to it, already in order.
    #[uniffi(default = [])]
    pub badges: Vec<FfiQualityBadge>,
}

impl From<model::EpisodeWithProgress> for FfiEpisodeWithProgress {
    fn from(value: model::EpisodeWithProgress) -> Self {
        Self {
            episode: value.episode.into(),
            progress: value.progress.map(Into::into),
            available: value.available,
            file_id: value.file_id,
            file_name: value.file_name,
            folder: value.folder,
            source_name: value.source_name,
            source_available: value.source_available,
            duration_ms: value.duration_ms,
            still: value.still.map(Into::into),
            source_id: value.source_id,
            locator: value.locator,
            size_bytes: value.size_bytes,
            resolution: value.resolution.map(Into::into),
            hdr_format: value.hdr_format.map(Into::into),
            has_atmos: value.has_atmos,
            bit_rate_bps: value.bit_rate_bps,
            badges: ffi_badges(value.badges),
        }
    }
}

/// A season with episodes in show detail.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiSeasonDetail {
    pub season: FfiSeason,
    pub episodes: Vec<FfiEpisodeWithProgress>,
    pub episode_count: u32,
    pub watched_count: u32,
    pub current_episode_number: Option<u32>,
    pub poster: Option<FfiArtRef>,
}

impl From<model::SeasonDetail> for FfiSeasonDetail {
    fn from(value: model::SeasonDetail) -> Self {
        Self {
            season: value.season.into(),
            episodes: value.episodes.into_iter().map(Into::into).collect(),
            episode_count: value.episode_count,
            watched_count: value.watched_count,
            current_episode_number: value.current_episode_number,
            poster: value.poster.map(Into::into),
        }
    }
}

/// Next episode to play for a show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNextUp {
    pub season_id: u64,
    pub episode_id: u64,
    pub season_number: u32,
    pub episode_number: u32,
    pub action: FfiPlayAction,
}

impl From<model::NextUp> for FfiNextUp {
    fn from(value: model::NextUp) -> Self {
        Self {
            season_id: value.season_id,
            episode_id: value.episode_id,
            season_number: value.season_number,
            episode_number: value.episode_number,
            action: value.action.into(),
        }
    }
}

/// Show detail with seasons, credits, artwork and next-up action.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiShowDetail {
    pub show: FfiShow,
    pub seasons: Vec<FfiSeasonDetail>,
    pub people: Vec<FfiCredit>,
    pub poster: Option<FfiArtRef>,
    pub backdrop: Option<FfiArtRef>,
    pub logo: Option<FfiArtRef>,
    pub next_up: Option<FfiNextUp>,
    /// What to draw next to it, already in order.
    #[uniffi(default = [])]
    pub badges: Vec<FfiQualityBadge>,
}

impl From<model::ShowDetail> for FfiShowDetail {
    fn from(value: model::ShowDetail) -> Self {
        Self {
            show: value.show.into(),
            seasons: value.seasons.into_iter().map(Into::into).collect(),
            people: value.people.into_iter().map(Into::into).collect(),
            poster: value.poster.map(Into::into),
            backdrop: value.backdrop.map(Into::into),
            logo: value.logo.map(Into::into),
            next_up: value.next_up.map(Into::into),
            badges: ffi_badges(value.badges),
        }
    }
}

/// Previous and next episodes relative to an episode.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiAdjacentEpisodes {
    pub previous: Option<FfiEpisode>,
    pub next: Option<FfiEpisode>,
    pub previous_available: Option<bool>,
    pub next_available: Option<bool>,
}

impl From<model::AdjacentEpisodes> for FfiAdjacentEpisodes {
    fn from(value: model::AdjacentEpisodes) -> Self {
        Self {
            previous: value.previous.map(Into::into),
            next: value.next.map(Into::into),
            previous_available: value.previous_available,
            next_available: value.next_available,
        }
    }
}

/// Library card shown in lists.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiLibraryItem {
    pub media_type: FfiMediaType,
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
    pub index_letter: String,
    pub poster: Option<FfiArtRef>,
    pub progress_percent: Option<u8>,
    pub season_count: Option<u32>,
    pub unwatched_episodes: Option<u32>,
    /// What to draw next to it, already in order.
    #[uniffi(default = [])]
    pub badges: Vec<FfiQualityBadge>,
}

impl From<model::LibraryItem> for FfiLibraryItem {
    fn from(value: model::LibraryItem) -> Self {
        Self {
            media_type: value.media_type.into(),
            id: value.id,
            title: value.title,
            original_title: value.original_title,
            year: value.year,
            overview: value.overview,
            rating: value.rating,
            genres: value.genres,
            added_at_epoch_sec: value.added_at_epoch_sec,
            watched: value.watched,
            last_played_at_epoch_sec: value.last_played_at_epoch_sec,
            available: value.available,
            index_letter: value.index_letter,
            poster: value.poster.map(Into::into),
            progress_percent: value.progress_percent,
            season_count: value.season_count,
            unwatched_episodes: value.unwatched_episodes,
            badges: ffi_badges(value.badges),
        }
    }
}

/// Continue-watching entry for a movie, show episode or standalone file.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiContinueWatchingItem {
    pub movie: Option<FfiMovie>,
    pub show: Option<FfiShow>,
    pub episode: Option<FfiEpisode>,
    pub file: Option<FfiLibraryFile>,
    pub file_id: u64,
    pub available: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub last_activity_at_epoch_sec: i64,
    pub poster: Option<FfiArtRef>,
    pub backdrop: Option<FfiArtRef>,
    pub logo: Option<FfiArtRef>,
    pub still: Option<FfiArtRef>,
    pub pause_frame: Option<FfiArtRef>,
    pub action: FfiPlayAction,
    /// Season of the episode finished just before `episode`, set together with
    /// `previous_episode_number` while `episode` has not been started.
    #[uniffi(default = None)]
    pub previous_season_number: Option<u32>,
    /// Number of the episode finished just before `episode`.
    #[uniffi(default = None)]
    pub previous_episode_number: Option<u32>,
}

impl From<model::ContinueWatchingItem> for FfiContinueWatchingItem {
    fn from(value: model::ContinueWatchingItem) -> Self {
        Self {
            movie: value.movie.map(Into::into),
            show: value.show.map(Into::into),
            episode: value.episode.map(Into::into),
            file: value.file.map(Into::into),
            file_id: value.file_id,
            available: value.available,
            position_ms: value.position_ms,
            duration_ms: value.duration_ms,
            last_activity_at_epoch_sec: value.last_activity_at_epoch_sec,
            poster: value.poster.map(Into::into),
            backdrop: value.backdrop.map(Into::into),
            logo: value.logo.map(Into::into),
            still: value.still.map(Into::into),
            pause_frame: value.pause_frame.map(Into::into),
            action: value.action.into(),
            previous_season_number: value.previous_season_number,
            previous_episode_number: value.previous_episode_number,
        }
    }
}

/// Filter fields for a library page.
#[derive(Debug, Clone, PartialEq, Eq, Default, uniffi::Record)]
pub struct FfiLibraryFilter {
    pub media_type: Option<FfiMediaType>,
    pub source_id: Option<u64>,
    pub watched: Option<bool>,
    pub genre: Option<String>,
    pub year_min: Option<u16>,
    pub year_max: Option<u16>,
    pub resolution: Option<FfiResolutionBucket>,
    pub hdr_format: Option<FfiHdrFormat>,
    pub keyword: Option<String>,
    /// Films, series or animation; `None` is all of them. The three do not
    /// overlap: anything with an animation genre is only animation.
    #[uniffi(default = None)]
    pub category: Option<FfiLibraryCategory>,
    /// Only titles added at least this many days ago and never opened.
    #[uniffi(default = None)]
    pub long_unwatched_days: Option<u32>,
    /// Only titles with a file in any HDR format.
    #[uniffi(default = false)]
    pub any_hdr: bool,
}

impl From<FfiLibraryFilter> for model::LibraryFilter {
    fn from(value: FfiLibraryFilter) -> Self {
        Self {
            media_type: value.media_type.map(Into::into),
            source_id: value.source_id,
            watched: value.watched,
            genre: value.genre,
            year_min: value.year_min,
            year_max: value.year_max,
            resolution: value.resolution.map(Into::into),
            hdr_format: value.hdr_format.map(Into::into),
            keyword: value.keyword,
            category: value.category.map(Into::into),
            long_unwatched_days: value.long_unwatched_days,
            any_hdr: value.any_hdr,
        }
    }
}

/// Query for one page of library cards.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLibraryQuery {
    pub filter: FfiLibraryFilter,
    pub sort: FfiLibrarySort,
    pub direction: FfiSortDirection,
    pub limit: u32,
    pub offset: u32,
    /// Put 8K, 4K and dynamic range badges on each card, for posters.
    #[uniffi(default = false)]
    pub poster_badges: bool,
}

impl Default for FfiLibraryQuery {
    fn default() -> Self {
        Self {
            filter: FfiLibraryFilter::default(),
            sort: FfiLibrarySort::AddedAt,
            direction: FfiSortDirection::Desc,
            limit: 50,
            offset: 0,
            poster_badges: false,
        }
    }
}

impl From<FfiLibraryQuery> for model::LibraryQuery {
    fn from(value: FfiLibraryQuery) -> Self {
        Self {
            filter: value.filter.into(),
            sort: value.sort.into(),
            direction: value.direction.into(),
            limit: value.limit as usize,
            offset: value.offset as usize,
            poster_badges: value.poster_badges,
        }
    }
}

/// One page of library cards with total count and revision.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiLibraryPage {
    pub items: Vec<FfiLibraryItem>,
    pub total: u64,
    pub revision: u64,
}

impl From<model::LibraryPage> for FfiLibraryPage {
    fn from(value: model::LibraryPage) -> Self {
        Self {
            items: value.items.into_iter().map(Into::into).collect(),
            total: value.total,
            revision: value.revision,
        }
    }
}

/// One facet value and its count.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFacetCount {
    pub value: String,
    pub count: u64,
}

impl From<model::FacetCount> for FfiFacetCount {
    fn from(value: model::FacetCount) -> Self {
        Self {
            value: value.value,
            count: value.count,
        }
    }
}

/// One source and its item count.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSourceFacet {
    pub source_id: u64,
    pub name: String,
    pub count: u64,
}

impl From<model::SourceFacet> for FfiSourceFacet {
    fn from(value: model::SourceFacet) -> Self {
        Self {
            source_id: value.source_id,
            name: value.name,
            count: value.count,
        }
    }
}

/// Counts for every library filter dimension.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLibraryFacets {
    pub types: Vec<FfiFacetCount>,
    pub sources: Vec<FfiSourceFacet>,
    pub watched: Vec<FfiFacetCount>,
    pub genres: Vec<FfiFacetCount>,
    pub years: Vec<FfiFacetCount>,
    pub resolutions: Vec<FfiFacetCount>,
    pub hdr_formats: Vec<FfiFacetCount>,
}

impl From<model::LibraryFacets> for FfiLibraryFacets {
    fn from(value: model::LibraryFacets) -> Self {
        Self {
            types: value.types.into_iter().map(Into::into).collect(),
            sources: value.sources.into_iter().map(Into::into).collect(),
            watched: value.watched.into_iter().map(Into::into).collect(),
            genres: value.genres.into_iter().map(Into::into).collect(),
            years: value.years.into_iter().map(Into::into).collect(),
            resolutions: value.resolutions.into_iter().map(Into::into).collect(),
            hdr_formats: value.hdr_formats.into_iter().map(Into::into).collect(),
        }
    }
}

/// The place of one search in the order they were asked for.
#[derive(uniffi::Object)]
pub struct FfiSearchTicket(pub(super) velox_storage::SearchTicket);

/// The folder the user is looking at, so that matches inside it come first.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchScope {
    pub source_id: u64,
    /// Path relative to the source root; empty means the root.
    pub folder: String,
}

impl From<FfiSearchScope> for model::SearchScope {
    fn from(value: FfiSearchScope) -> Self {
        Self {
            source_id: value.source_id,
            folder: value.folder,
        }
    }
}

/// How far a movie or episode has been played.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchProgress {
    pub position_ms: u64,
    pub duration_ms: u64,
}

impl From<model::SearchProgress> for FfiSearchProgress {
    fn from(value: model::SearchProgress) -> Self {
        Self {
            position_ms: value.position_ms,
            duration_ms: value.duration_ms,
        }
    }
}

/// A movie or show in search results or in a person's works.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchMedia {
    pub media_type: FfiMediaType,
    pub id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    /// The first two genres.
    pub genres: Vec<String>,
    pub poster: Option<FfiArtRef>,
    /// Movies only.
    pub progress: Option<FfiSearchProgress>,
    /// Shows only: the episode to watch next.
    pub next_up: Option<FfiNextUp>,
    pub watched: bool,
    /// The source of a file that would play is online.
    pub available: bool,
    /// The actor this item matched through, when no title matched.
    pub matched_person: Option<String>,
}

impl From<model::SearchMedia> for FfiSearchMedia {
    fn from(value: model::SearchMedia) -> Self {
        Self {
            media_type: value.media_type.into(),
            id: value.id,
            title: value.title,
            original_title: value.original_title,
            year: value.year,
            genres: value.genres,
            poster: value.poster.map(Into::into),
            progress: value.progress.map(Into::into),
            next_up: value.next_up.map(Into::into),
            watched: value.watched,
            available: value.available,
            matched_person: value.matched_person,
        }
    }
}

/// One episode in search results.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchEpisode {
    pub episode_id: u64,
    pub show_id: u64,
    pub show_title: String,
    pub season_number: u32,
    pub episode_number: u32,
    pub title: String,
    pub still: Option<FfiArtRef>,
    /// The file that would play.
    pub file_id: u64,
    pub progress: Option<FfiSearchProgress>,
    pub watched: bool,
    pub available: bool,
}

impl From<model::SearchEpisode> for FfiSearchEpisode {
    fn from(value: model::SearchEpisode) -> Self {
        Self {
            episode_id: value.episode_id,
            show_id: value.show_id,
            show_title: value.show_title,
            season_number: value.season_number,
            episode_number: value.episode_number,
            title: value.title,
            still: value.still.map(Into::into),
            file_id: value.file_id,
            progress: value.progress.map(Into::into),
            watched: value.watched,
            available: value.available,
        }
    }
}

/// What a file has been recognised as.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSearchFileOwner {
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

impl From<model::SearchFileOwner> for FfiSearchFileOwner {
    fn from(value: model::SearchFileOwner) -> Self {
        match value {
            model::SearchFileOwner::Movie { movie_id, title } => Self::Movie { movie_id, title },
            model::SearchFileOwner::Episode {
                episode_id,
                show_id,
                show_title,
                season_number,
                episode_number,
                title,
            } => Self::Episode {
                episode_id,
                show_id,
                show_title,
                season_number,
                episode_number,
                title,
            },
        }
    }
}

/// A folder or video file whose name matched.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchFile {
    pub source_id: u64,
    pub source_name: String,
    /// Path relative to the source root, including the name.
    pub path: String,
    /// Known to the library database, so it can be played by id.
    pub file_id: Option<u64>,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub owner: Option<FfiSearchFileOwner>,
    /// The source is online.
    pub available: bool,
}

impl From<model::SearchFile> for FfiSearchFile {
    fn from(value: model::SearchFile) -> Self {
        Self {
            source_id: value.source_id,
            source_name: value.source_name,
            path: value.path,
            file_id: value.file_id,
            is_dir: value.is_dir,
            size_bytes: value.size_bytes,
            owner: value.owner.map(Into::into),
            available: value.available,
        }
    }
}

/// A person with at least one visible work.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchPerson {
    pub id: u64,
    pub name: String,
    pub avatar: Option<FfiArtRef>,
    /// Visible movies and shows the person is credited in.
    pub work_count: u32,
}

impl From<model::SearchPerson> for FfiSearchPerson {
    fn from(value: model::SearchPerson) -> Self {
        Self {
            id: value.id,
            name: value.name,
            avatar: value.avatar.map(Into::into),
            work_count: value.work_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchMediaGroup {
    pub items: Vec<FfiSearchMedia>,
    /// More results exist than the limit allowed.
    pub has_more: bool,
}

impl From<model::SearchGroup<model::SearchMedia>> for FfiSearchMediaGroup {
    fn from(value: model::SearchGroup<model::SearchMedia>) -> Self {
        Self {
            items: value.items.into_iter().map(Into::into).collect(),
            has_more: value.has_more,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchEpisodeGroup {
    pub items: Vec<FfiSearchEpisode>,
    /// More results exist than the limit allowed.
    pub has_more: bool,
}

impl From<model::SearchGroup<model::SearchEpisode>> for FfiSearchEpisodeGroup {
    fn from(value: model::SearchGroup<model::SearchEpisode>) -> Self {
        Self {
            items: value.items.into_iter().map(Into::into).collect(),
            has_more: value.has_more,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchFileGroup {
    pub items: Vec<FfiSearchFile>,
    /// More results exist than the limit allowed.
    pub has_more: bool,
}

impl From<model::SearchGroup<model::SearchFile>> for FfiSearchFileGroup {
    fn from(value: model::SearchGroup<model::SearchFile>) -> Self {
        Self {
            items: value.items.into_iter().map(Into::into).collect(),
            has_more: value.has_more,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchPersonGroup {
    pub items: Vec<FfiSearchPerson>,
    /// More results exist than the limit allowed.
    pub has_more: bool,
}

impl From<model::SearchGroup<model::SearchPerson>> for FfiSearchPersonGroup {
    fn from(value: model::SearchGroup<model::SearchPerson>) -> Self {
        Self {
            items: value.items.into_iter().map(Into::into).collect(),
            has_more: value.has_more,
        }
    }
}

/// Everything one query found, in the groups the search page shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchResults {
    /// Matches inside the current folder.
    pub here: FfiSearchFileGroup,
    /// The movie or show whose title matches best.
    pub best: Option<FfiSearchMedia>,
    pub media: FfiSearchMediaGroup,
    pub episodes: FfiSearchEpisodeGroup,
    pub files: FfiSearchFileGroup,
    pub people: FfiSearchPersonGroup,
}

impl From<model::SearchResults> for FfiSearchResults {
    fn from(value: model::SearchResults) -> Self {
        Self {
            here: value.here.into(),
            best: value.best.map(Into::into),
            media: value.media.into(),
            episodes: value.episodes.into(),
            files: value.files.into(),
            people: value.people.into(),
        }
    }
}

/// Media entries and files that still need matching.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiUnmatchedItems {
    pub movies: Vec<FfiMovie>,
    pub shows: Vec<FfiShow>,
    pub episodes: Vec<FfiEpisode>,
    pub files: Vec<FfiLibraryFile>,
}

impl From<model::UnmatchedItems> for FfiUnmatchedItems {
    fn from(value: model::UnmatchedItems) -> Self {
        Self {
            movies: value.movies.into_iter().map(Into::into).collect(),
            shows: value.shows.into_iter().map(Into::into).collect(),
            episodes: value.episodes.into_iter().map(Into::into).collect(),
            files: value.files.into_iter().map(Into::into).collect(),
        }
    }
}

/// One file directly inside a browsed folder.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFolderFile {
    pub file_id: u64,
    pub locator: String,
    pub movie_id: Option<u64>,
    pub movie_title: Option<String>,
    pub episode_id: Option<u64>,
    pub episode_title: Option<String>,
    pub progress: Option<FfiPlayState>,
    pub watched: bool,
}

impl From<model::FolderFile> for FfiFolderFile {
    fn from(value: model::FolderFile) -> Self {
        Self {
            file_id: value.file_id,
            locator: value.locator,
            movie_id: value.movie_id,
            movie_title: value.movie_title,
            episode_id: value.episode_id,
            episode_title: value.episode_title,
            progress: value.progress.map(Into::into),
            watched: value.watched,
        }
    }
}

/// A configured media source.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSource {
    pub id: u64,
    pub kind: FfiSourceKind,
    pub name: String,
    pub address: String,
    pub options: String,
    pub credential_ref: Option<String>,
    pub sort_order: i64,
    pub available: bool,
    pub last_scan_at_epoch_sec: Option<i64>,
    pub last_scan_status: Option<FfiScanStatus>,
    pub last_scan_message: Option<String>,
    pub created_at_epoch_sec: i64,
    /// Whether the whole source has ever been scanned to the end: every folder
    /// listed and every title recognized. `last_scan_status` already says
    /// completed once the folders are listed, while titles are still arriving,
    /// so use this to tell a first scan from a later one. A source without any
    /// video counts once scanned. Failed, cancelled and one-folder scans do
    /// not set it, and nothing unsets it while the source keeps its titles.
    pub first_scan_done: bool,
}

impl From<model::Source> for FfiSource {
    fn from(value: model::Source) -> Self {
        Self {
            id: value.id,
            kind: value.kind.into(),
            name: value.name,
            address: value.address,
            options: value.options,
            credential_ref: value.credential_ref,
            sort_order: value.sort_order,
            available: value.available,
            last_scan_at_epoch_sec: value.last_scan_at_epoch_sec,
            last_scan_status: value.last_scan_status.map(Into::into),
            last_scan_message: value.last_scan_message,
            created_at_epoch_sec: value.created_at_epoch_sec,
            first_scan_done: value.first_full_scan_at_epoch_sec.is_some(),
        }
    }
}

/// Input for creating or updating a source.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSourceInput {
    pub kind: FfiSourceKind,
    pub name: String,
    pub address: String,
    pub options: String,
    pub credential_ref: Option<String>,
}

impl From<FfiSourceInput> for model::SourceInput {
    fn from(value: FfiSourceInput) -> Self {
        Self {
            kind: value.kind.into(),
            name: value.name,
            address: value.address,
            options: value.options,
            credential_ref: value.credential_ref,
        }
    }
}

/// Folder inclusion rule of a source.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLibraryFolderRule {
    pub path: String,
    pub included: bool,
    pub kind: FfiFolderKind,
}

impl From<model::LibraryFolderRule> for FfiLibraryFolderRule {
    fn from(value: model::LibraryFolderRule) -> Self {
        Self {
            path: value.path,
            included: value.included,
            kind: value.kind.into(),
        }
    }
}

impl From<FfiLibraryFolderRule> for model::LibraryFolderRule {
    fn from(value: FfiLibraryFolderRule) -> Self {
        Self {
            path: value.path,
            included: value.included,
            kind: value.kind.into(),
        }
    }
}

/// Folder pinned to the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPinnedFolder {
    pub source_id: u64,
    pub path: String,
    pub sort_order: i64,
}

impl From<model::PinnedFolder> for FfiPinnedFolder {
    fn from(value: model::PinnedFolder) -> Self {
        Self {
            source_id: value.source_id,
            path: value.path,
            sort_order: value.sort_order,
        }
    }
}

/// Saved audio and subtitle track preferences for one scope.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTrackPreference {
    pub scope_id: String,
    pub preferred_audio_lang: Option<String>,
    pub preferred_audio_track_id: Option<i64>,
    pub preferred_subtitle_lang: Option<String>,
    pub preferred_subtitle_track_id: Option<i64>,
    pub preferred_subtitle_lang_2: Option<String>,
    pub preferred_subtitle_track_id_2: Option<i64>,
    pub subtitles_enabled: bool,
}

impl From<TrackPreference> for FfiTrackPreference {
    fn from(value: TrackPreference) -> Self {
        Self {
            scope_id: value.scope_id,
            preferred_audio_lang: value.preferred_audio_lang,
            preferred_audio_track_id: value.preferred_audio_track_id,
            preferred_subtitle_lang: value.preferred_subtitle_lang,
            preferred_subtitle_track_id: value.preferred_subtitle_track_id,
            preferred_subtitle_lang_2: value.preferred_subtitle_lang_2,
            preferred_subtitle_track_id_2: value.preferred_subtitle_track_id_2,
            subtitles_enabled: value.subtitles_enabled,
        }
    }
}

impl From<FfiTrackPreference> for TrackPreference {
    fn from(value: FfiTrackPreference) -> Self {
        Self {
            scope_id: value.scope_id,
            preferred_audio_lang: value.preferred_audio_lang,
            preferred_audio_track_id: value.preferred_audio_track_id,
            preferred_subtitle_lang: value.preferred_subtitle_lang,
            preferred_subtitle_track_id: value.preferred_subtitle_track_id,
            preferred_subtitle_lang_2: value.preferred_subtitle_lang_2,
            preferred_subtitle_track_id_2: value.preferred_subtitle_track_id_2,
            subtitles_enabled: value.subtitles_enabled,
        }
    }
}

/// Previous state of one file for undo.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWatchedFileState {
    pub file_id: u64,
    pub state: Option<FfiPlayState>,
}

impl From<model::WatchedFileState> for FfiWatchedFileState {
    fn from(value: model::WatchedFileState) -> Self {
        Self {
            file_id: value.file_id,
            state: value.state.map(Into::into),
        }
    }
}

impl From<FfiWatchedFileState> for model::WatchedFileState {
    fn from(value: FfiWatchedFileState) -> Self {
        Self {
            file_id: value.file_id,
            state: value.state.map(Into::into),
        }
    }
}

/// Undo record returned by watched-marking operations.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWatchedChange {
    pub previous: Vec<FfiWatchedFileState>,
}

impl From<model::WatchedChange> for FfiWatchedChange {
    fn from(value: model::WatchedChange) -> Self {
        Self {
            previous: value.previous.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<FfiWatchedChange> for model::WatchedChange {
    fn from(value: FfiWatchedChange) -> Self {
        Self {
            previous: value.previous.into_iter().map(Into::into).collect(),
        }
    }
}
