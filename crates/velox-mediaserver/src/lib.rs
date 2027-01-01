//! Media server client abstraction for Jellyfin and Emby.
//!
//! The crate exposes a dyn-compatible [`MediaServer`] trait, tolerant parsing of server
//! responses, classified errors, and an entry point that probes, logs in, or restores a
//! stored session. Plex is intentionally not implemented yet; the backend boundary keeps
//! room for adding it later.
//!
//! Emby support is implemented from the published Emby API documentation and validated
//! with a local fake server. It has not been verified against a real Emby server.

#![warn(missing_docs)]

mod backend;
mod client;
mod error;
mod parse;
mod types;
mod url_util;

use crate::client::{probe_exact_base_url, probe_server, ServerClient};
pub use crate::error::MediaServerError;
pub use crate::types::{
    AllItemsPage, Chapter, ClientOptions, CollectionKind, HdrKind, ImageType, ItemPage, ItemPerson,
    ItemQuery, Library, LibraryPage, MediaItem, MediaKind, MediaSort, MediaTrack, MediaVersion,
    PlayMethod, PlaybackDelivery, PlaybackMode, PlaybackPlan, PlaybackReport, PlaybackRequest,
    QueryDetail, QuickConnectChallenge, QuickConnectStatus, RequestSpec, ServerCapabilities,
    ServerInfo, ServerKind, Session, SortOrder, SubtitleRequest, TimeRange, TrackKind,
    TranscodeOptions, UnavailableSubtitle, UserItemData, DEFAULT_PAGE_SIZE, JELLYFIN_MIN_VERSION,
};
use async_trait::async_trait;
use std::sync::Arc;
pub use velox_protocol::CertificateInfo;

/// A connected media server client.
///
/// Obtain an implementation with [`connect`], [`login`], or [`resume`]. The trait is
/// dyn-compatible and thread-safe so callers can share an `Arc<dyn MediaServer>` across
/// concurrent tasks.
#[async_trait]
pub trait MediaServer: Send + Sync {
    /// Public information detected during probing.
    fn server_info(&self) -> &ServerInfo;

    /// Current login session snapshot, if authenticated.
    fn session(&self) -> Option<Session>;

    /// Optional features supported by this server/user, for hiding unavailable UI.
    fn capabilities(&self) -> ServerCapabilities;

    /// Logs in with a username and password, replacing any current session.
    async fn login(&self, username: &str, password: &str) -> Result<Session, MediaServerError>;

    /// Logs out and asks the server to invalidate the access token.
    async fn logout(&self) -> Result<(), MediaServerError>;

    /// Starts a Quick Connect challenge (Jellyfin only).
    async fn quick_connect_begin(&self) -> Result<QuickConnectChallenge, MediaServerError>;

    /// Polls a Quick Connect challenge. Stores the session when authorized.
    async fn quick_connect_poll(
        &self,
        challenge: &QuickConnectChallenge,
    ) -> Result<QuickConnectStatus, MediaServerError>;

    /// Cancels polling for a Quick Connect challenge locally.
    fn quick_connect_cancel(&self, challenge: &QuickConnectChallenge);

    /// Lists media libraries / user views.
    async fn list_libraries(&self) -> Result<LibraryPage, MediaServerError>;

    /// Lists items with pagination and filters.
    async fn list_items(&self, query: &ItemQuery) -> Result<ItemPage, MediaServerError>;

    /// Fetches all matching items in 500-item pages, deduplicating by item id.
    async fn list_all_items(&self, query: &ItemQuery) -> Result<AllItemsPage, MediaServerError>;

    /// Fetches a single item's details.
    async fn get_item(&self, item_id: &str) -> Result<MediaItem, MediaServerError>;

    /// Lists seasons of a series.
    async fn list_seasons(&self, series_id: &str) -> Result<ItemPage, MediaServerError>;

    /// Lists episodes of a series, optionally filtered to one season.
    async fn list_episodes(
        &self,
        series_id: &str,
        season_id: Option<&str>,
    ) -> Result<ItemPage, MediaServerError>;

    /// Lists continue-watching items.
    async fn list_resume(&self, start_index: u32, limit: u32)
        -> Result<ItemPage, MediaServerError>;

    /// Lists next-up episodes.
    async fn list_next_up(
        &self,
        series_id: Option<&str>,
        start_index: u32,
        limit: u32,
    ) -> Result<ItemPage, MediaServerError>;

    /// Returns the next episode after `after_item_id`, or the first unwatched episode.
    async fn next_episode(
        &self,
        series_id: &str,
        after_item_id: Option<&str>,
    ) -> Result<Option<MediaItem>, MediaServerError>;

    /// Lists recently added items.
    async fn list_latest(
        &self,
        parent_id: Option<&str>,
        limit: u32,
    ) -> Result<ItemPage, MediaServerError>;

    /// Builds an authenticated image request with optional width and cache tag.
    fn image_request(
        &self,
        item_id: &str,
        image_type: ImageType,
        index: Option<u32>,
        max_width: Option<u32>,
        tag: Option<&str>,
    ) -> Result<RequestSpec, MediaServerError>;

    /// Builds an image request using the item's server-provided image tag.
    fn item_image_request(
        &self,
        item: &MediaItem,
        image_type: ImageType,
        max_width: Option<u32>,
    ) -> Result<RequestSpec, MediaServerError> {
        let tag_from_map = item.image_tags.get(image_type.as_str()).map(String::as_str);
        let (target_id, tag) = match image_type {
            ImageType::Primary => {
                if let Some(tag) = item.primary_image_tag.as_deref() {
                    (item.id.as_str(), Some(tag))
                } else if let (Some(tag), Some(series_id)) = (
                    item.series_primary_image_tag.as_deref(),
                    item.series_id.as_deref(),
                ) {
                    (series_id, Some(tag))
                } else {
                    (item.id.as_str(), tag_from_map)
                }
            }
            ImageType::Backdrop => {
                if let Some(tag) = item.backdrop_image_tags.first() {
                    (item.id.as_str(), Some(tag.as_str()))
                } else {
                    (item.id.as_str(), tag_from_map)
                }
            }
            _ => (item.id.as_str(), tag_from_map),
        };
        self.image_request(target_id, image_type, None, max_width, tag)
    }

    /// Builds the request for the original file of one version, without asking
    /// the server to prepare playback.
    fn stream_request(
        &self,
        item_id: &str,
        media_source_id: &str,
    ) -> Result<RequestSpec, MediaServerError>;

    /// Builds the request for one subtitle stream as a file in `format`
    /// (`srt`, `ass`, `vtt`, `pgssub`, ...).
    fn subtitle_request(
        &self,
        item_id: &str,
        media_source_id: &str,
        stream_index: i32,
        format: &str,
    ) -> Result<RequestSpec, MediaServerError>;

    /// Builds a direct-play or transcoded playback plan.
    async fn playback_plan(
        &self,
        request: PlaybackRequest,
    ) -> Result<PlaybackPlan, MediaServerError>;

    /// Reports playback start.
    async fn report_playback_start(&self, report: &PlaybackReport) -> Result<(), MediaServerError>;

    /// Reports playback progress. The caller decides the reporting interval.
    async fn report_playback_progress(
        &self,
        report: &PlaybackReport,
    ) -> Result<(), MediaServerError>;

    /// Reports playback stop.
    async fn report_playback_stopped(
        &self,
        report: &PlaybackReport,
    ) -> Result<(), MediaServerError>;

    /// Marks an item watched or unwatched; `played_at_epoch_sec` is when it was
    /// watched, if that was not now.
    async fn set_played(
        &self,
        item_id: &str,
        played: bool,
        played_at_epoch_sec: Option<i64>,
    ) -> Result<(), MediaServerError>;

    /// Writes the user's position and played flag of an item.
    async fn set_user_data(
        &self,
        item_id: &str,
        position_ms: u64,
        played: bool,
        last_played_at_epoch_sec: Option<i64>,
    ) -> Result<(), MediaServerError>;

    /// Stops an active transcoding session.
    async fn stop_transcode_session(&self, play_session_id: &str) -> Result<(), MediaServerError>;
}

/// Probes a server address without logging in.
///
/// Handles missing schemes (tries HTTPS then HTTP), missing ports (tries 8096), reverse
/// proxy sub-paths, and trailing slashes. This is the only entry point that follows
/// redirects to a different host or port and succeeds; it reports that with
/// [`ServerInfo::host_changed`] and the final [`ServerInfo::base_url`]. No credentials
/// are sent.
pub async fn probe(address: &str, options: &ClientOptions) -> Result<ServerInfo, MediaServerError> {
    let outcome = probe_server(address, options).await?;
    Ok(outcome.info)
}

/// Probes the server and returns an unauthenticated client.
///
/// Returns [`MediaServerError::AddressChanged`] with the resolved `base_url` if probing
/// ends at a different address than the supplied one, before creating a client. A same
/// host `http` to `https` upgrade on the default ports is allowed. After asking the
/// user, retry with the returned address.
pub async fn connect(
    address: &str,
    options: &ClientOptions,
) -> Result<Arc<dyn MediaServer>, MediaServerError> {
    let outcome = probe_server(address, options).await?;
    if outcome.info.host_changed {
        return Err(MediaServerError::AddressChanged {
            base_url: outcome.info.base_url,
        });
    }
    let client = ServerClient::new(
        outcome.backend,
        outcome.info,
        outcome.base_url,
        options.clone(),
        None,
    )?;
    Ok(Arc::new(client))
}

/// Probes the server and logs in with username/password.
///
/// Returns [`MediaServerError::AddressChanged`] with the resolved `base_url` if probing
/// ends at a different address than the supplied one, before sending the username or
/// password. A same host `http` to `https` upgrade on the default ports is allowed.
/// After asking the user, retry with the returned address.
pub async fn login(
    address: &str,
    username: &str,
    password: &str,
    options: &ClientOptions,
) -> Result<Arc<dyn MediaServer>, MediaServerError> {
    let outcome = probe_server(address, options).await?;
    if outcome.info.host_changed {
        return Err(MediaServerError::AddressChanged {
            base_url: outcome.info.base_url,
        });
    }
    let client = ServerClient::new(
        outcome.backend,
        outcome.info,
        outcome.base_url,
        options.clone(),
        None,
    )?;
    client.login(username, password).await?;
    Ok(Arc::new(client))
}

/// Restores a previously stored session by connecting only to its stored `base_url`.
///
/// No scheme/port probing or fallback is performed. If the stored server redirects to a
/// different address, returns [`MediaServerError::AddressChanged`] with the resolved
/// `base_url` (without query tokens) before sending the stored token; a same host `http`
/// to `https` upgrade on the default ports is allowed. After asking the user, retry
/// [`login`] (or [`probe`]) with the returned address.
///
/// Returns [`MediaServerError::NotAuthenticated`] if the stored session belongs to a
/// different server id.
pub async fn resume(
    session: Session,
    options: &ClientOptions,
) -> Result<Arc<dyn MediaServer>, MediaServerError> {
    let base_url =
        url::Url::parse(&session.base_url).map_err(|_| MediaServerError::InvalidAddress)?;
    if !matches!(base_url.scheme(), "http" | "https") || base_url.host_str().is_none() {
        return Err(MediaServerError::InvalidAddress);
    }
    let outcome = probe_exact_base_url(&base_url, options).await?;
    if outcome.info.host_changed {
        return Err(MediaServerError::AddressChanged {
            base_url: outcome.info.base_url,
        });
    }
    if outcome.info.server_id != session.server_id {
        return Err(MediaServerError::NotAuthenticated);
    }
    let mut resume_options = options.clone();
    resume_options.device_id = session.device_id.clone();
    let client = ServerClient::new(
        outcome.backend,
        outcome.info,
        outcome.base_url,
        resume_options,
        Some(session),
    )?;
    client.refresh_current_user().await?;
    Ok(Arc::new(client))
}
