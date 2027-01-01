//! Public session types and the shared playback service handle.

use crate::core::types::{Recalled, TrackWrite};
use crate::progress::ProgressStore;
use crate::shell::Inner;
pub use crate::shell::PendingOpen;
use crate::subtitles::CompanionProvider;
#[cfg(test)]
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use thiserror::Error;
use velox_player::{OpenErrorCategory, PlayerConfig, PlayerError};
use velox_preview::PreviewIdentity;
use velox_protocol::source::BoxFuture;
use velox_protocol::ReadAheadConfig;
use velox_protocol::{ErrorCategory, MediaSource, ProtocolError, ProxyError};

/// Monotonic millisecond clock used for periodic progress saves.
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}

/// Wall-clock monotonic implementation.
#[derive(Debug)]
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}

/// Controllable clock for tests.
#[derive(Debug, Default)]
pub struct ManualClock {
    ms: AtomicU64,
}

impl ManualClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn advance(&self, delta: Duration) {
        self.ms
            .fetch_add(delta.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.ms.load(Ordering::SeqCst))
    }
}

/// Where playback should start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartAt {
    Resume,
    Beginning,
    Position(u64),
}

/// Options for opening one media item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub file_id: Option<u64>,
    pub title: Option<String>,
    pub start_at: StartAt,
    pub paused: bool,
}

impl Default for OpenRequest {
    fn default() -> Self {
        Self {
            file_id: None,
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        }
    }
}

/// Where media comes from.
pub enum MediaLocation {
    /// An absolute local path passed straight to mpv.
    LocalPath(PathBuf),
    /// A file descriptor (owned by the resolved media) duplicated for each load.
    #[cfg(unix)]
    Fd {
        fd: std::os::unix::io::OwnedFd,
        filename: Option<String>,
    },
    /// A file descriptor on non-Unix platforms.
    #[cfg(not(unix))]
    Fd { fd: i32, filename: Option<String> },
    /// An arbitrary media source served through the shared local proxy.
    Source {
        source: Arc<dyn MediaSource>,
        filename: String,
    },
}

/// A companion subtitle that was found and not downloaded, as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleOffer {
    pub subtitle: crate::subtitles::SkippedCompanionSubtitle,
    /// Set while it is being downloaded because it was asked for.
    pub downloaded_bytes: Option<u64>,
}

/// Media resolved by a [`MediaResolver`], ready to be loaded by the session.
pub struct ResolvedMedia {
    pub location: MediaLocation,
    /// Display filename used for titles, proxy URLs, and companion subtitle
    /// matching.
    pub filename: String,
    /// Optional provider for discovering and downloading companion subtitles.
    pub subtitle_provider: Option<Arc<dyn CompanionProvider>>,
    /// The library file picked, when it is not the one the item was listed
    /// with. Progress is saved under it and resumed from it.
    pub file_id: Option<u64>,
    hold: Mutex<Option<MediaHold>>,
    playing_mark: Option<PlayingMark>,
    watch: Option<MakePlaybackWatch>,
    /// Which file this is, so its seek bar pictures can be kept on disk.
    pub preview_identity: Option<PreviewIdentity>,
    /// The server converts the file while it plays.
    pub transcoded: bool,
    track_memory: Option<Arc<dyn TrackMemory>>,
}

/// Keeps the track choices and delays of one media. Both calls may block: they
/// run off the player's threads.
pub trait TrackMemory: Send + Sync {
    fn recall(&self) -> Recalled;
    /// The black bars kept for the file.
    fn bars(&self) -> Option<velox_preview::bars::FoundBars>;
    /// A failure is logged and otherwise ignored.
    fn write(&self, write: TrackWrite) -> Result<(), String>;
}

/// Something that must stay alive while a local file is current, for example a
/// folder grant. It is dropped when other media replaces the file, on `stop`
/// and on `close`, or right away if the file never loads.
pub type MediaHold = Box<dyn std::any::Any + Send + Sync>;

/// Told where the current media is while it can play; dropped when it no longer
/// is. Neither may block.
pub trait PlaybackWatch: Send {
    fn at(&mut self, position_ms: u64, paused: bool);
}

/// Makes the watch of one playback.
pub type MakePlaybackWatch = Box<dyn Fn() -> Box<dyn PlaybackWatch> + Send + Sync>;

/// Makes a hold that marks a media source as being played.
pub type PlayingMark = Box<dyn Fn() -> MediaHold + Send + Sync>;

impl ResolvedMedia {
    pub fn new(location: MediaLocation, filename: impl Into<String>) -> Self {
        Self {
            location,
            filename: filename.into(),
            subtitle_provider: None,
            file_id: None,
            hold: Mutex::new(None),
            playing_mark: None,
            watch: None,
            preview_identity: None,
            transcoded: false,
            track_memory: None,
        }
    }

    /// Lets the session remember the tracks chosen for this media.
    pub fn with_track_memory(mut self, memory: Arc<dyn TrackMemory>) -> Self {
        self.track_memory = Some(memory);
        self
    }

    pub(crate) fn track_memory(&self) -> Option<Arc<dyn TrackMemory>> {
        self.track_memory.clone()
    }

    pub fn with_preview_identity(mut self, identity: PreviewIdentity) -> Self {
        self.preview_identity = Some(identity);
        self
    }

    /// The server converts the file while it plays, so there are no seek bar
    /// pictures.
    pub fn transcoded(mut self) -> Self {
        self.transcoded = true;
        self
    }

    pub fn with_file_id(mut self, file_id: Option<u64>) -> Self {
        self.file_id = file_id;
        self
    }

    /// Keeps `hold` for as long as this media is current.
    pub fn with_hold(mut self, hold: MediaHold) -> Self {
        self.hold = Mutex::new(Some(hold));
        self
    }

    /// The hold `mark` makes is kept while this media is current and can still
    /// play: not after it has ended or failed. A retry makes a new one.
    pub fn with_playing_mark(mut self, mark: PlayingMark) -> Self {
        self.playing_mark = Some(mark);
        self
    }

    /// Each time the media starts to be playable, `watch` makes a new watch.
    pub fn with_watch(mut self, watch: MakePlaybackWatch) -> Self {
        self.watch = Some(watch);
        self
    }

    pub(crate) fn make_watch(&self) -> Option<Box<dyn PlaybackWatch>> {
        self.watch.as_ref().map(|watch| watch())
    }

    pub(crate) fn take_hold(&self) -> Option<MediaHold> {
        self.hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub(crate) fn make_playing_mark(&self) -> Option<MediaHold> {
        self.playing_mark.as_ref().map(|mark| mark())
    }

    pub fn with_subtitle_provider(mut self, provider: Arc<dyn CompanionProvider>) -> Self {
        self.subtitle_provider = Some(provider);
        self
    }
}

/// Asynchronously resolves a playable media location.
///
/// `resolve` runs without the session operation lock. Cancelling `cancel`
/// must stop the operation promptly and return [`SessionError::Cancelled`].
pub trait MediaResolver: Send + Sync {
    fn resolve<'a>(
        &'a self,
        cancel: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>>;

    /// When the item may start without being picked. Read once, when the
    /// queue takes the item.
    fn plays_on_its_own(&self) -> crate::queue::PlaysOnItsOwn {
        crate::queue::PlaysOnItsOwn::Always
    }

    /// Like `resolve`, for a retry after a failure: whatever connection the
    /// item was using is to be made again, with what is saved now.
    fn resolve_again<'a>(
        &'a self,
        cancel: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        self.resolve(cancel)
    }

    /// Connects to the same file once more, to read seek bar pictures beside
    /// playback. Must not change which file the item plays, and must not need
    /// anything `resolve` used up.
    fn resolve_beside<'a>(
        &'a self,
        cancel: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        self.resolve(cancel)
    }

    /// What a caller of [`PlayerSession::queue_contents`] attached to the
    /// item, to be downcast.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

/// Where an external subtitle comes from.
pub enum SubtitleLocation {
    LocalPath(PathBuf),
    Fd {
        fd: i32,
        filename: Option<String>,
    },
    Source {
        source: Arc<dyn MediaSource>,
        filename: String,
    },
}

/// Session construction options.
pub struct SessionOptions {
    pub player: PlayerConfig,
    pub cache_dir: PathBuf,
    pub progress_store: Arc<dyn ProgressStore>,
    pub clock: Arc<dyn Clock>,
    pub read_ahead: ReadAheadConfig,
    pub progress_interval: Duration,
    pub flush_timeout: Duration,
    pub cache_limit_bytes: u64,
    pub companion_limit: usize,
    pub shuffle_seed: Option<u64>,
    pub companion_read_timeout: Duration,
}

impl SessionOptions {
    pub fn new(player: PlayerConfig, cache_dir: PathBuf) -> Self {
        Self {
            player,
            cache_dir,
            progress_store: Arc::new(crate::progress::InMemoryProgressStore::new()),
            clock: Arc::new(SystemClock::new()),
            read_ahead: ReadAheadConfig::default(),
            progress_interval: Duration::from_secs(10),
            flush_timeout: Duration::from_secs(2),
            cache_limit_bytes: crate::subtitles::MAX_SUBTITLE_CACHE_BYTES,
            companion_limit: crate::subtitles::MAX_COMPANION_SUBTITLES,
            shuffle_seed: None,
            companion_read_timeout: Duration::from_secs(10),
        }
    }
}

/// Session error with structured categories for native callers.
#[derive(Debug, Error)]
pub enum SessionError {
    #[error("invalid argument for {field}: {reason}")]
    InvalidArgument { field: &'static str, reason: String },
    #[error("invalid state: {0}")]
    InvalidState(String),
    #[error("unsupported: {feature}")]
    Unsupported { feature: String },
    #[error("playback error: {0}")]
    Player(#[from] PlayerError),
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("proxy error: {0}")]
    Proxy(#[from] ProxyError),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("subtitle too large (limit {limit} bytes)")]
    SubtitleTooLarge { limit: u64 },
    #[error("session is closed")]
    Closed,
    #[error("operation cancelled")]
    Cancelled,
}

impl SessionError {
    /// Maps this error to the category exposed in player state.
    pub fn open_error_category(&self) -> OpenErrorCategory {
        match self {
            SessionError::Protocol(error) => map_error_category(error.category()),
            SessionError::Proxy(_) => OpenErrorCategory::Io,
            SessionError::Io(_) => OpenErrorCategory::Io,
            SessionError::Unsupported { .. } => OpenErrorCategory::Unsupported,
            SessionError::SubtitleTooLarge { .. } => OpenErrorCategory::TooLarge,
            SessionError::Cancelled => OpenErrorCategory::Interrupted,
            SessionError::Player(_)
            | SessionError::InvalidArgument { .. }
            | SessionError::InvalidState(_)
            | SessionError::Closed => OpenErrorCategory::Other,
        }
    }
}

fn map_error_category(category: ErrorCategory) -> OpenErrorCategory {
    match category {
        ErrorCategory::Io => OpenErrorCategory::Io,
        ErrorCategory::Unauthorized => OpenErrorCategory::Unauthorized,
        ErrorCategory::PermissionDenied => OpenErrorCategory::PermissionDenied,
        ErrorCategory::NotFound => OpenErrorCategory::NotFound,
        ErrorCategory::Unreachable => OpenErrorCategory::Unreachable,
        ErrorCategory::Timeout => OpenErrorCategory::Timeout,
        ErrorCategory::Interrupted => OpenErrorCategory::Interrupted,
        ErrorCategory::SourceChanged => OpenErrorCategory::SourceChanged,
        ErrorCategory::Unsupported => OpenErrorCategory::Unsupported,
        ErrorCategory::InvalidResponse => OpenErrorCategory::InvalidResponse,
        ErrorCategory::InvalidRange => OpenErrorCategory::InvalidRange,
        ErrorCategory::Transient => OpenErrorCategory::Transient,
        ErrorCategory::CertificateUntrusted => OpenErrorCategory::CertificateUntrusted,
        ErrorCategory::TooLarge => OpenErrorCategory::TooLarge,
    }
}

/// Complete playback session.
pub struct PlayerSession {
    pub(crate) inner: Arc<Inner>,
    pub(crate) public: bool,
}

impl Clone for PlayerSession {
    fn clone(&self) -> Self {
        if self.public {
            self.inner.public_handles.fetch_add(1, Ordering::SeqCst);
        }
        Self {
            inner: Arc::clone(&self.inner),
            public: self.public,
        }
    }
}

// Re-export the test-only helpers that tests still call on the public type.
impl PlayerSession {
    #[cfg(test)]
    pub(crate) fn test_proxy_arc(&self) -> Option<Arc<velox_protocol::LocalRangeProxy>> {
        self.inner
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn test_proxy_count(&self) -> usize {
        self.test_proxy_arc()
            .map(|proxy| proxy.registration_count())
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn test_health_subscriptions(&self) -> usize {
        self.inner
            .health_subscriptions
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn test_token(&self) -> Option<String> {
        self.inner
            .resources
            .registrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .next()
            .map(|registration| registration.token.clone())
    }

    #[cfg(test)]
    pub(crate) fn test_block_on<F: Future>(&self, future: F) -> F::Output {
        self.inner.runtime_handle.block_on(future)
    }

    #[cfg(test)]
    pub(crate) fn test_sleep_tick_count(&self) -> usize {
        self.inner
            .timer
            .get()
            .map(|timer| timer.wake_count())
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn test_fail_current_health(&self) {
        self.test_fail_current_health_with(ErrorCategory::Unauthorized);
    }

    #[cfg(test)]
    pub(crate) fn test_fail_current_health_with(&self, category: ErrorCategory) {
        let registration = self
            .inner
            .resources
            .registrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .next()
            .copied();
        if let Some(registration) = registration {
            self.inner.run_health_before_connection_hook();
            let category = match category {
                ErrorCategory::Io => velox_player::ConnectionLostKind::Io,
                ErrorCategory::Unauthorized => velox_player::ConnectionLostKind::Unauthorized,
                ErrorCategory::PermissionDenied => {
                    velox_player::ConnectionLostKind::PermissionDenied
                }
                ErrorCategory::NotFound => velox_player::ConnectionLostKind::NotFound,
                ErrorCategory::Unreachable => velox_player::ConnectionLostKind::Unreachable,
                ErrorCategory::Timeout => velox_player::ConnectionLostKind::Timeout,
                ErrorCategory::Interrupted => velox_player::ConnectionLostKind::Interrupted,
                ErrorCategory::SourceChanged => velox_player::ConnectionLostKind::SourceChanged,
                ErrorCategory::Unsupported => velox_player::ConnectionLostKind::Unsupported,
                ErrorCategory::InvalidResponse => velox_player::ConnectionLostKind::InvalidResponse,
                ErrorCategory::InvalidRange => velox_player::ConnectionLostKind::InvalidRange,
                ErrorCategory::Transient => velox_player::ConnectionLostKind::Transient,
                ErrorCategory::CertificateUntrusted => {
                    velox_player::ConnectionLostKind::CertificateUntrusted
                }
                ErrorCategory::TooLarge => velox_player::ConnectionLostKind::TooLarge,
            };
            self.inner
                .feed_input(crate::core::types::Input::SourceHealth {
                    registration,
                    health: crate::core::types::Health::Failed {
                        category,
                        message: "injected failure".into(),
                    },
                });
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_scan_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .scan = hook;
    }

    /// Runs before each directory entry a local subtitle scan reads.
    #[cfg(test)]
    pub(crate) fn set_test_scan_entry_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .scan_entry = hook;
    }

    #[cfg(test)]
    pub(crate) fn set_test_add_sub_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .add_sub = hook;
    }

    #[cfg(test)]
    pub(crate) fn set_test_add_subtitle_check_hook(
        &self,
        hook: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .add_subtitle_check = hook;
    }

    #[cfg(test)]
    pub(crate) fn set_test_open_after_subscribe_hook(&self, hook: Option<crate::shell::UrlHook>) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .open_after_subscribe = hook;
    }

    #[cfg(test)]
    pub(crate) fn set_test_health_before_connection_hook(
        &self,
        hook: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .health_before_connection = hook;
    }

    #[cfg(test)]
    pub(crate) fn set_test_open_before_probe_hook(
        &self,
        hook: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .open_before_probe = hook;
    }
}
