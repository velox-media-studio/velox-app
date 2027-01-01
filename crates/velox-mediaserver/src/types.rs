//! Public data types returned by the media server abstraction.

use crate::url_util::is_token_key;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

/// Minimum supported Jellyfin server version.
///
/// `/UserViews` and the current `/UserItems/Resume` and `/UserPlayedItems` routes
/// were introduced in Jellyfin 10.9.0.
pub const JELLYFIN_MIN_VERSION: &str = "10.9.0";

/// Default page size used when an item query does not specify a limit.
pub const DEFAULT_PAGE_SIZE: u32 = 100;

/// Supported media server families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ServerKind {
    /// Jellyfin server (OpenAPI 12.x).
    Jellyfin,
    /// Emby server (documented REST API).
    Emby,
}

/// Result of probing a server without logging in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInfo {
    /// Detected server family.
    pub kind: ServerKind,
    /// Human readable server name.
    pub name: String,
    /// Server version string.
    pub version: String,
    /// Stable server identifier.
    pub server_id: String,
    /// Normalized final base URL including any reverse proxy sub-path.
    pub base_url: String,
    /// Whether the final base URL uses HTTPS.
    pub encrypted: bool,
    /// Whether the resolved address differs from the supplied one under the
    /// address-change rule (same host with an `http` to `https` upgrade on the default
    /// ports is not a change; a different host, port, scheme downgrade, or non-default
    /// upgrade is).
    ///
    /// Only [`crate::probe`] reports this flag and still succeeds. [`crate::connect`],
    /// [`crate::login`], and [`crate::resume`] refuse the change with
    /// [`crate::MediaServerError::AddressChanged`] before sending credentials.
    pub host_changed: bool,
}

/// Login data suitable for serializing into the platform keychain.
///
/// `Debug` output redacts the access token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// Server identifier the session belongs to.
    pub server_id: String,
    /// User identifier on that server.
    pub user_id: String,
    /// User name used for display.
    pub username: String,
    /// Access token sent in authenticated requests.
    pub token: String,
    /// Device identifier used when the session was created.
    pub device_id: String,
    /// Final normalized base URL discovered during probing.
    pub base_url: String,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("server_id", &self.server_id)
            .field("user_id", &self.user_id)
            .field("username", &self.username)
            .field("token", &"<redacted>")
            .field("device_id", &self.device_id)
            .field("base_url", &self.base_url)
            .finish()
    }
}

/// Client configuration shared by probing and authenticated requests.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Device name sent in authorization headers.
    pub device_name: String,
    /// Stable device identifier sent in authorization headers.
    pub device_id: String,
    /// Client version sent in authorization headers.
    pub client_version: String,
    /// Accept self-signed or otherwise invalid TLS certificates for this server.
    ///
    /// Prefer [`Self::pinned_cert_sha256`] so self-signed certificates are verified
    /// against an explicit SHA-256 fingerprint instead of disabling TLS validation.
    pub allow_invalid_certs: bool,
    /// Optional SHA-256 fingerprint (64 hex chars, optional colons/spaces) of an
    /// explicitly trusted server certificate. Takes precedence over `allow_invalid_certs`.
    pub pinned_cert_sha256: Option<String>,
    /// TCP/TLS connection timeout. Defaults to 10 seconds.
    pub connect_timeout: Duration,
    /// Whole request timeout. Defaults to 30 seconds.
    pub request_timeout: Duration,
    /// Optional minimum spacing between requests to one server.
    pub request_interval: Duration,
    /// Local deadline for a Quick Connect challenge. Defaults to 10 minutes.
    pub quick_connect_timeout: Duration,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            device_name: "Velox".to_string(),
            device_id: uuid::Uuid::new_v4().to_string(),
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            allow_invalid_certs: false,
            pinned_cert_sha256: None,
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
            request_interval: Duration::ZERO,
            quick_connect_timeout: Duration::from_secs(600),
        }
    }
}

impl ClientOptions {
    /// Pins a single server TLS certificate by its SHA-256 fingerprint.
    pub fn with_pinned_cert_sha256(mut self, fingerprint: impl Into<String>) -> Self {
        self.pinned_cert_sha256 = Some(fingerprint.into());
        self
    }
}

/// Optional features reported by a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerCapabilities {
    /// Quick Connect login is available.
    pub quick_connect: bool,
    /// Server-side video transcoding is available.
    pub transcoding: bool,
    /// HLS transcoding output is available.
    pub hls_transcoding: bool,
    /// Intro/outro media segments can be queried.
    pub media_segments: bool,
    /// Playback start/progress/stop reporting is available.
    pub playback_reporting: bool,
    /// Watched/unwatched state can be changed.
    pub mark_played: bool,
    /// Items can expose multiple versions and tracks.
    pub multi_version: bool,
    /// Image resizing parameters are supported.
    pub image_resizing: bool,
}

/// An HTTP request description for images, streams, or subtitles.
///
/// `Debug` output redacts credential-bearing headers.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestSpec {
    /// Absolute request URL. Token query parameters are not included.
    pub url: String,
    /// Request headers, including authorization for the server.
    pub headers: Vec<(String, String)>,
}

impl RequestSpec {
    /// Returns the first header value matching `name` case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

impl fmt::Debug for RequestSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(key, value)| {
                if is_sensitive_header(key) {
                    (key.as_str(), "<redacted>")
                } else {
                    (key.as_str(), value.as_str())
                }
            })
            .collect();
        f.debug_struct("RequestSpec")
            .field("url", &redact_url(&self.url))
            .field("headers", &headers)
            .finish()
    }
}

impl Serialize for RequestSpec {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(key, value)| {
                if is_sensitive_header(key) {
                    (key.as_str(), "<redacted>")
                } else {
                    (key.as_str(), value.as_str())
                }
            })
            .collect();
        let mut state = serializer.serialize_struct("RequestSpec", 2)?;
        state.serialize_field("url", &redact_url(&self.url))?;
        state.serialize_field("headers", &headers)?;
        state.end()
    }
}

fn is_sensitive_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("x-emby-token")
        || name.eq_ignore_ascii_case("cookie")
        || name.to_ascii_lowercase().contains("token")
}

fn redact_url(raw: &str) -> String {
    let Ok(mut url) = url::Url::parse(raw) else {
        return raw.to_string();
    };
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    if !pairs.iter().any(|(key, _)| is_token_key(key)) {
        return raw.to_string();
    }
    url.set_query(None);
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            if is_token_key(&key) {
                query.append_pair(&key, "<redacted>");
            } else {
                query.append_pair(&key, &value);
            }
        }
    }
    url.to_string()
}

/// Media item kind. Unknown server values map to [`MediaKind::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MediaKind {
    /// Movie.
    Movie,
    /// Series parent.
    Series,
    /// Season parent.
    Season,
    /// Episode.
    Episode,
    /// Audio track or album item.
    Audio,
    /// Generic video.
    Video,
    /// Music album.
    MusicAlbum,
    /// Music artist.
    MusicArtist,
    /// Playlist.
    Playlist,
    /// Box set collection.
    BoxSet,
    /// Folder.
    Folder,
    /// Photo.
    Photo,
    /// Unrecognized or missing item type.
    Unknown,
}

/// Library collection kind. Unknown server values map to [`CollectionKind::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CollectionKind {
    /// Movies library.
    Movies,
    /// TV shows library.
    TvShows,
    /// Music library.
    Music,
    /// Music videos library.
    MusicVideos,
    /// Trailers library.
    Trailers,
    /// Home videos library.
    HomeVideos,
    /// Box sets library.
    BoxSets,
    /// Books library.
    Books,
    /// Photos library.
    Photos,
    /// Live TV library.
    LiveTv,
    /// Playlists library.
    Playlists,
    /// Generic folders library.
    Folders,
    /// Unrecognized or missing collection type.
    Unknown,
}

/// A media library / user view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    /// Library identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Collection kind when reported.
    pub collection_type: CollectionKind,
    /// Image tag for the library primary image.
    pub primary_image_tag: Option<String>,
}

/// Libraries returned by a server plus the number of malformed entries skipped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryPage {
    /// Parsed libraries.
    pub libraries: Vec<Library>,
    /// Number of entries skipped because required fields were missing/invalid.
    pub skipped: u32,
}

/// User playback state attached to an item.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UserItemData {
    /// Whether the server marks the item as played.
    pub played: bool,
    /// Saved resume position in milliseconds.
    pub playback_position_ms: u64,
    /// Number of times the item was played.
    pub play_count: Option<u32>,
    /// Whether the item is a favorite.
    pub is_favorite: bool,
    /// Last reported played percentage in the range 0..=100.
    pub played_percentage: Option<f32>,
    /// Server-provided count of unplayed children.
    pub unplayed_item_count: Option<u32>,
    /// When the user last played the item, in seconds since 1970.
    #[serde(default)]
    pub last_played_at_epoch_sec: Option<i64>,
    /// The server said whether it is played: without this the other fields
    /// are only defaults.
    #[serde(default)]
    pub reported: bool,
}

/// A track inside a media version.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaTrack {
    /// Codec profile.
    #[serde(default)]
    pub profile: Option<String>,
    /// Bit rate of this stream.
    #[serde(default)]
    pub bitrate_bps: Option<u64>,
    /// Frames per second times 1000.
    #[serde(default)]
    pub frame_rate_milli: Option<u32>,
    /// HDR kind of a video stream. Dolby Vision wins over what it is layered on.
    #[serde(default)]
    pub hdr: Option<HdrKind>,
    /// Dolby Vision profile.
    #[serde(default)]
    pub dolby_vision_profile: Option<u8>,
    /// HDR10+ data is present, also next to Dolby Vision.
    #[serde(default)]
    pub hdr10_plus: bool,
    /// The audio stream carries Dolby Atmos.
    #[serde(default)]
    pub atmos: bool,
    /// Version this track belongs to, when parsed inside a media version.
    pub media_source_id: Option<String>,
    /// Stream index used in playback requests.
    pub index: i32,
    /// Track kind.
    pub kind: TrackKind,
    /// Codec name reported by the server.
    pub codec: Option<String>,
    /// ISO language code or server language tag.
    pub language: Option<String>,
    /// Display title or title.
    pub title: Option<String>,
    /// Default track flag.
    pub is_default: bool,
    /// Forced subtitle flag.
    pub is_forced: bool,
    /// External subtitle flag.
    pub is_external: bool,
    /// Whether a subtitle track is text-based rather than graphical.
    pub is_text_subtitle: bool,
    /// Video width in pixels.
    pub width: Option<u32>,
    /// Video height in pixels.
    pub height: Option<u32>,
    /// Audio channel count.
    pub channels: Option<u32>,
    #[serde(skip)]
    pub(crate) delivery_url: Option<String>,
}

impl MediaTrack {
    pub(crate) fn delivery_url(&self) -> Option<&str> {
        self.delivery_url.as_deref()
    }
}

impl fmt::Debug for MediaTrack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaTrack")
            .field("media_source_id", &self.media_source_id)
            .field("index", &self.index)
            .field("kind", &self.kind)
            .field("codec", &self.codec)
            .field("language", &self.language)
            .field("title", &self.title)
            .field("is_default", &self.is_default)
            .field("is_forced", &self.is_forced)
            .field("is_external", &self.is_external)
            .field("is_text_subtitle", &self.is_text_subtitle)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("channels", &self.channels)
            .finish()
    }
}

/// Track kind. Unknown server values map to [`TrackKind::Other`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TrackKind {
    /// Video stream.
    Video,
    /// Audio stream.
    Audio,
    /// Subtitle stream.
    Subtitle,
    /// Any other stream type.
    Other,
}

/// A playable media version (one media source).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaVersion {
    /// Media source identifier.
    pub id: String,
    /// Display name of the version/source.
    pub name: Option<String>,
    /// Source container string as reported by the server.
    pub container: Option<String>,
    /// Source file size in bytes.
    pub size_bytes: Option<u64>,
    /// Duration in milliseconds.
    pub duration_ms: u64,
    /// Source bitrate in bits per second.
    pub bitrate_bps: Option<u32>,
    /// All tracks in this version.
    pub tracks: Vec<MediaTrack>,
    /// A disc image or disc folder, which cannot be streamed as one file.
    #[serde(default)]
    pub disc: bool,
    /// The file's name on the server's disk. Its folders are never kept.
    #[serde(default)]
    pub file_name: Option<String>,
}

/// A browse-able media item.
///
/// Missing optional fields default to empty values; unknown enum strings are preserved
/// as `Unknown`/`Other` variants so one odd entry does not break a whole page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaItem {
    /// TMDB id.
    #[serde(default)]
    pub tmdb_id: Option<u64>,
    /// IMDb id.
    #[serde(default)]
    pub imdb_id: Option<String>,
    /// TVDB id.
    #[serde(default)]
    pub tvdb_id: Option<String>,
    /// Community rating out of 10.
    #[serde(default)]
    pub rating: Option<f64>,
    /// Premiere or release date, `YYYY-MM-DD`.
    #[serde(default)]
    pub premiere_date: Option<String>,
    /// Cast and crew in the server's order.
    #[serde(default)]
    pub people: Vec<ItemPerson>,
    /// Last episode number of a file that holds several episodes.
    #[serde(default)]
    pub index_number_end: Option<u32>,
    /// A placeholder without a file, such as an episode that has not aired.
    #[serde(default)]
    pub is_virtual: bool,
    /// Item identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Original title when reported.
    pub original_title: Option<String>,
    /// Item kind.
    pub kind: MediaKind,
    /// Synopsis.
    pub overview: Option<String>,
    /// Production year.
    pub production_year: Option<u16>,
    /// Episode/item index number.
    pub index_number: Option<u32>,
    /// Season/parent index number.
    pub parent_index_number: Option<u32>,
    /// Parent series identifier.
    pub series_id: Option<String>,
    /// Parent series name.
    pub series_name: Option<String>,
    /// Parent season identifier.
    pub season_id: Option<String>,
    /// Parent season name.
    pub season_name: Option<String>,
    /// Primary container string.
    pub container: Option<String>,
    /// Runtime in milliseconds.
    pub duration_ms: u64,
    /// Genres.
    pub genres: Vec<String>,
    /// Primary image tag on this item.
    pub primary_image_tag: Option<String>,
    /// Backdrop image tags on this item.
    pub backdrop_image_tags: Vec<String>,
    /// Primary image tag of the parent series, when reported.
    pub series_primary_image_tag: Option<String>,
    /// User-specific playback state.
    pub user_data: UserItemData,
    /// Media versions/media sources included in the response.
    pub versions: Vec<MediaVersion>,
    /// Chapters included in the response.
    pub chapters: Vec<Chapter>,
    /// Additional image tags keyed by image type.
    pub image_tags: BTreeMap<String, String>,
}

/// Result of fetching all matching items page by page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AllItemsPage {
    /// Deduplicated items collected across all pages.
    pub items: Vec<MediaItem>,
    /// Whether the collected item count matched the server-reported total.
    pub complete: bool,
    /// Last total record count reported by the server.
    pub total: Option<u32>,
    /// Sum of malformed entries skipped across pages.
    pub skipped: u32,
}

/// A page of items plus the number of malformed entries skipped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemPage {
    /// Parsed media items.
    pub items: Vec<MediaItem>,
    /// Total record count reported by the server, if available.
    pub total: Option<u32>,
    /// Index of the first returned item.
    pub start_index: u32,
    /// Number of malformed entries skipped during parsing.
    pub skipped: u32,
}

/// Sort field for item queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MediaSort {
    /// Sort by name.
    Name,
    /// Sort by date added to the server.
    DateCreated,
    /// Sort by premiere date.
    PremiereDate,
    /// Sort by production year.
    ProductionYear,
    /// Sort by runtime.
    Runtime,
    /// Random order.
    Random,
    /// Sort by last played date.
    DatePlayed,
    /// Sort by play count.
    PlayCount,
    /// Sort by community rating.
    CommunityRating,
    /// Sort by critic rating.
    CriticRating,
    /// Sort by series name.
    SeriesSortName,
}

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    /// Ascending order.
    Ascending,
    /// Descending order.
    Descending,
}

/// How much an item list returns for each item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryDetail {
    /// What browsing shows.
    #[default]
    Browse,
    /// Everything a library import stores.
    Library,
    /// The same without cast and crew.
    LibraryNoPeople,
    /// Little more than the id, to find what was removed.
    IdsOnly,
    /// Little more than the id and the user's playback state.
    UserData,
}

/// HDR kind of a video stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HdrKind {
    /// HDR10.
    Hdr10,
    /// HDR10+.
    Hdr10Plus,
    /// Hybrid log-gamma.
    Hlg,
    /// Dolby Vision.
    DolbyVision,
}

/// A person credited on an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemPerson {
    /// Name.
    pub name: String,
    /// Character played, for actors.
    pub role: Option<String>,
    /// The server's person type, such as `Actor` or `Director`.
    pub kind: String,
}

/// Filters and pagination for listing items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemQuery {
    /// Only these items; empty means no such limit.
    pub ids: Vec<String>,
    /// Parent library/folder identifier; omit for the root.
    pub parent_id: Option<String>,
    /// Zero-based start index.
    pub start_index: u32,
    /// Maximum entries to return; omit for the server default.
    pub limit: Option<u32>,
    /// Restrict to these item kinds; empty means all kinds.
    pub kinds: Vec<MediaKind>,
    /// `Some(true)` for watched, `Some(false)` for unwatched, `None` for either.
    pub watched: Option<bool>,
    /// Only items with a saved position.
    pub resumable: bool,
    /// Genre/category filter.
    pub genre: Option<String>,
    /// Production year filter.
    pub year: Option<u16>,
    /// Search term.
    pub search_term: Option<String>,
    /// Sort field.
    pub sort_by: Option<MediaSort>,
    /// Sort direction.
    pub sort_order: Option<SortOrder>,
    /// Whether to search recursively under `parent_id`.
    pub recursive: bool,
    /// Only items the server saved at or after this time.
    pub min_date_saved_epoch_sec: Option<i64>,
    /// How much to return for each item.
    pub detail: QueryDetail,
}

impl Default for ItemQuery {
    fn default() -> Self {
        Self {
            ids: Vec::new(),
            parent_id: None,
            start_index: 0,
            limit: None,
            kinds: Vec::new(),
            watched: None,
            resumable: false,
            genre: None,
            year: None,
            search_term: None,
            sort_by: None,
            sort_order: None,
            recursive: true,
            min_date_saved_epoch_sec: None,
            detail: QueryDetail::Browse,
        }
    }
}

/// Image type for image requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageType {
    /// Primary poster.
    Primary,
    /// Backdrop.
    Backdrop,
    /// Thumbnail.
    Thumb,
    /// Logo.
    Logo,
    /// Art / clear art.
    Art,
    /// Banner.
    Banner,
    /// Disc image.
    Disc,
    /// Box art.
    Box,
    /// Screenshot.
    Screenshot,
    /// Menu image.
    Menu,
    /// Chapter image.
    Chapter,
    /// Box rear.
    BoxRear,
    /// Profile image.
    Profile,
}

impl ImageType {
    /// Returns the server path/query token for this image type.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "Primary",
            Self::Backdrop => "Backdrop",
            Self::Thumb => "Thumb",
            Self::Logo => "Logo",
            Self::Art => "Art",
            Self::Banner => "Banner",
            Self::Disc => "Disc",
            Self::Box => "Box",
            Self::Screenshot => "Screenshot",
            Self::Menu => "Menu",
            Self::Chapter => "Chapter",
            Self::BoxRear => "BoxRear",
            Self::Profile => "Profile",
        }
    }
}

/// A Quick Connect challenge shown to the user before polling.
#[derive(Clone)]
pub struct QuickConnectChallenge {
    /// User-facing code to enter on the server's authorization page.
    pub code: String,
    pub(crate) secret: String,
    pub(crate) created_at: std::time::Instant,
}

impl fmt::Debug for QuickConnectChallenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QuickConnectChallenge")
            .field("code", &self.code)
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// Result of polling a Quick Connect challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickConnectStatus {
    /// User has not authorized the code yet.
    Pending,
    /// User authorized the code and a session was created.
    Authorized(Session),
    /// The challenge expired locally or on the server.
    Expired,
    /// The caller cancelled polling for this challenge.
    Cancelled,
}

/// Playback mode requested by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackMode {
    /// Play the original file directly.
    Direct,
    /// Request server transcoding with the given limits/selection.
    Transcode(TranscodeOptions),
}

/// Limits and track selection for server transcoding.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranscodeOptions {
    /// Maximum output bitrate in bits per second.
    pub max_bitrate_bps: Option<u32>,
    /// Maximum output video width in pixels.
    pub max_width: Option<u32>,
    /// Maximum output video height in pixels.
    pub max_height: Option<u32>,
    /// Selected audio stream index.
    pub audio_stream_index: Option<i32>,
    /// Selected subtitle stream index.
    pub subtitle_stream_index: Option<i32>,
}

/// Request parameters for building a playback plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackRequest {
    /// Item to play.
    pub item_id: String,
    /// Specific media source/version id; `None` selects the server default.
    pub media_source_id: Option<String>,
    /// Direct play or transcoding mode.
    pub mode: PlaybackMode,
}

impl PlaybackRequest {
    /// Creates a direct-play request.
    pub fn direct(item_id: impl Into<String>) -> Self {
        Self {
            item_id: item_id.into(),
            media_source_id: None,
            mode: PlaybackMode::Direct,
        }
    }

    /// Creates a transcode request.
    pub fn transcode(item_id: impl Into<String>, options: TranscodeOptions) -> Self {
        Self {
            item_id: item_id.into(),
            media_source_id: None,
            mode: PlaybackMode::Transcode(options),
        }
    }

    /// Selects a specific media version/source id.
    pub fn with_media_source(mut self, media_source_id: impl Into<String>) -> Self {
        self.media_source_id = Some(media_source_id.into());
        self
    }
}

/// Delivery format of a playback plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackDelivery {
    /// Direct file/stream playback.
    Direct,
    /// HLS playlist playback.
    Hls,
}

/// Playback method sent in progress reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayMethod {
    /// Direct play of the original file.
    DirectPlay,
    /// Direct stream/remux.
    DirectStream,
    /// Server transcoding.
    Transcode,
}

impl PlayMethod {
    /// Returns the server wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DirectPlay => "DirectPlay",
            Self::DirectStream => "DirectStream",
            Self::Transcode => "Transcode",
        }
    }
}

/// A chapter marker in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// Chapter start in milliseconds.
    pub start_ms: u64,
    /// Chapter name.
    pub name: Option<String>,
    /// Chapter image tag when available.
    pub image_tag: Option<String>,
}

/// A time range in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRange {
    /// Inclusive start in milliseconds.
    pub start_ms: u64,
    /// Exclusive end in milliseconds.
    pub end_ms: u64,
}

/// A request for an external subtitle stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubtitleRequest {
    /// Media source/version identifier the subtitle belongs to.
    pub media_source_id: String,
    /// Subtitle stream index.
    pub stream_index: i32,
    /// Subtitle language when reported.
    pub language: Option<String>,
    /// Subtitle title when reported.
    pub title: Option<String>,
    /// Subtitle codec/format when reported.
    pub format: Option<String>,
    /// HTTP request to fetch the subtitle, including auth headers.
    pub request: RequestSpec,
}

/// A subtitle stream that cannot be fetched as a separate request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnavailableSubtitle {
    /// Media source/version identifier the subtitle belongs to.
    pub media_source_id: String,
    /// Subtitle stream index.
    pub stream_index: i32,
    /// Subtitle language when reported.
    pub language: Option<String>,
    /// Subtitle title when reported.
    pub title: Option<String>,
    /// Subtitle codec/format when reported.
    pub format: Option<String>,
}

/// Complete plan for playing an item.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaybackPlan {
    /// Playlist or file request including auth headers.
    pub request: RequestSpec,
    /// Direct or HLS delivery.
    pub delivery: PlaybackDelivery,
    /// Size of the selected source file in bytes, when reported.
    pub file_size_bytes: Option<u64>,
    /// Container of the delivered stream.
    pub container: Option<String>,
    /// Server playback session id (or generated fallback if omitted).
    pub play_session_id: String,
    /// Selected media version/source id.
    pub media_source_id: String,
    /// All available media versions.
    pub versions: Vec<MediaVersion>,
    /// All tracks across all versions.
    pub tracks: Vec<MediaTrack>,
    /// Requests for external subtitles of the selected version.
    pub external_subtitles: Vec<SubtitleRequest>,
    /// Subtitle streams that cannot be fetched separately.
    pub unavailable_subtitles: Vec<UnavailableSubtitle>,
    /// Chapters of the item.
    pub chapters: Vec<Chapter>,
    /// Intro segment range when reported by the server.
    pub intro: Option<TimeRange>,
    /// Outro/credits segment range when reported by the server.
    pub outro: Option<TimeRange>,
    /// Selected audio stream index.
    pub audio_stream_index: Option<i32>,
    /// Selected subtitle stream index.
    pub subtitle_stream_index: Option<i32>,
}

/// Playback reporting payload. Caller controls how often progress is reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackReport {
    /// Playing item id.
    pub item_id: String,
    /// Selected media source/version id.
    pub media_source_id: Option<String>,
    /// Server playback session id.
    pub play_session_id: Option<String>,
    /// Playback position in milliseconds.
    pub position_ms: u64,
    /// Paused state.
    pub is_paused: bool,
    /// Playback method to report.
    pub play_method: PlayMethod,
    /// Selected audio stream index.
    pub audio_stream_index: Option<i32>,
    /// Selected subtitle stream index.
    pub subtitle_stream_index: Option<i32>,
}

pub(crate) fn ms_to_ticks(ms: u64) -> i64 {
    let capped = ms.saturating_mul(10_000).min(i64::MAX as u64);
    capped as i64
}

pub(crate) fn ticks_to_ms(ticks: i64) -> u64 {
    if ticks <= 0 {
        0
    } else {
        (ticks as u64) / 10_000
    }
}
