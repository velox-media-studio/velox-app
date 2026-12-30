//! Complete playback service: opens media, drives the controller, keeps the
//! shared local proxy and remote health in sync, saves resume progress in the
//! background, and prepares external subtitles.

use crate::progress::{InMemoryProgressStore, ProgressSample, ProgressStore, ProgressWriter};
use crate::subtitles::{
    infer_subtitle_metadata, language_rank, normalize_language_preference, prepare_local_subtitle,
    prepare_subtitle_bytes_with_hint, scan_companion_subtitles, MAX_SUBTITLE_CACHE_BYTES,
    MAX_TEXT_SUBTITLE_BYTES,
};
#[cfg(unix)]
use std::fs::File;
use std::future::Future;
#[cfg(unix)]
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::runtime::{Handle, Runtime};
use tokio_util::sync::CancellationToken;
use velox_model::library::is_in_progress;
use velox_player::{
    ConnectionLostKind, ConnectionState, EndFileReason, LoadRequest, MpvBridge, PlaybackController,
    PlaybackStatus, PlayerConfig, PlayerError, PlayerEvent, PlayerListener, PlayerState,
    PropertyValue, SeekMode, SubtitleRole, TrackType,
};
use velox_protocol::{
    ErrorCategory, HttpClient, HttpConfig, LocalRangeProxy, MediaSource, ProtocolError,
    ProxyAddrStatus, ProxyError, ReadAheadConfig, SourceHealth,
};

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
    /// A file descriptor (owned by the session) duplicated for each load.
    Fd { fd: i32, filename: Option<String> },
    /// An arbitrary media source served through the shared local proxy.
    Source {
        source: Arc<dyn MediaSource>,
        filename: String,
    },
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

enum PreparedSubtitleLocation {
    LocalPath(PathBuf),
    #[cfg(unix)]
    Fd {
        file: File,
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
}

impl SessionOptions {
    pub fn new(player: PlayerConfig, cache_dir: PathBuf) -> Self {
        Self {
            player,
            cache_dir,
            progress_store: Arc::new(InMemoryProgressStore::new()),
            clock: Arc::new(SystemClock::new()),
            read_ahead: ReadAheadConfig::default(),
            progress_interval: Duration::from_secs(10),
            flush_timeout: Duration::from_secs(2),
            cache_limit_bytes: MAX_SUBTITLE_CACHE_BYTES,
            companion_limit: crate::subtitles::MAX_COMPANION_SUBTITLES,
        }
    }
}

#[cfg(test)]
#[derive(Default)]
struct TestHooks {
    scan: Option<Arc<dyn Fn() + Send + Sync>>,
    add_sub: Option<Arc<dyn Fn() + Send + Sync>>,
    add_subtitle_check: Option<Arc<dyn Fn() + Send + Sync>>,
    open_after_subscribe: Option<Arc<dyn Fn() + Send + Sync>>,
    health_before_sample: Option<Arc<dyn Fn() + Send + Sync>>,
    health_before_connection: Option<Arc<dyn Fn() + Send + Sync>>,
    open_before_probe: Option<Arc<dyn Fn() + Send + Sync>>,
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

/// Whether media in this state still has something to read.
fn can_play(status: PlaybackStatus) -> bool {
    !matches!(status, PlaybackStatus::Ended | PlaybackStatus::Error)
}

enum CurrentMedia {
    /// The hold, if any, lives exactly as long as this media is current.
    LocalPath(PathBuf, #[allow(dead_code)] Option<MediaHold>),
    #[cfg(unix)]
    Fd(std::os::unix::io::OwnedFd),
    Proxy {
        token: String,
        playing: Option<Playing>,
    },
}

impl CurrentMedia {
    fn token(&self) -> Option<&str> {
        match self {
            CurrentMedia::Proxy { token, .. } => Some(token),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum SubtitleSelect {
    Explicit(bool),
    Auto,
}

#[derive(Debug, Clone)]
struct SubtitleDescriptor {
    mpv_path: PathBuf,
    title: String,
    lang: String,
    language: Option<String>,
    forced: bool,
    default: bool,
    same_name_without_language: bool,
    sort_name: String,
    companion: bool,
}

#[derive(Debug, Clone)]
struct PendingSubtitle {
    generation: u64,
    descriptor: SubtitleDescriptor,
    select: SubtitleSelect,
}

#[derive(Debug, Clone)]
struct ReloadRestore {
    audio_track_id: Option<i64>,
    subtitle_track_id: Option<Option<i64>>,
    secondary_track_id: Option<Option<i64>>,
    selected_external_filename: Option<String>,
    selected_secondary_external_filename: Option<String>,
    audio_delay_ms: i64,
    subtitle_delay_ms: i64,
}

struct SessionMutable {
    current: Option<CurrentMedia>,
    token: Option<String>,
    file_id: Option<u64>,
    /// Counts explicit opens; retries and reloads keep it.
    open_id: u64,
    /// Counts every load, to discard background work for a replaced one.
    load_generation: u64,
    loaded: bool,
    completed_written: bool,
    health: SourceHealth,
    pending_subtitles: Vec<PendingSubtitle>,
    subtitle_worker_generation: Option<u64>,
    external_subtitles: Vec<SubtitleDescriptor>,
    user_subtitle_choice: bool,
    audio_track: Option<i64>,
    subtitle_track: Option<Option<i64>>,
    secondary_subtitle_track: Option<Option<i64>>,
    selected_external_subtitle: Option<String>,
    selected_secondary_external_subtitle: Option<String>,
    companion_video: Option<PathBuf>,
    audio_delay_ms: Option<i64>,
    subtitle_delay_ms: Option<i64>,
    last_periodic_save: Duration,
    closed: bool,
}

struct ProbeState {
    generation: u64,
    cancel: Option<CancellationToken>,
    closed: bool,
}

struct Inner {
    bridge: Arc<dyn MpvBridge>,
    controller: PlaybackController,
    config: Mutex<PlayerConfig>,
    options: SessionOptions,
    handle: Handle,
    proxy: Mutex<Option<Arc<LocalRangeProxy>>>,
    http: Mutex<Option<Arc<HttpClient>>>,
    state: Mutex<SessionMutable>,
    state_cv: Condvar,
    probe: Mutex<ProbeState>,
    op_lock: Mutex<()>,
    writer: Arc<ProgressWriter>,
    shutdown: CancellationToken,
    #[cfg(test)]
    test_hooks: Mutex<TestHooks>,
}

mod pending;
use pending::Playing;
pub use pending::{MediaHold, PendingOpen, PlayingMark};

/// Complete playback session.
///
/// Each app process creates exactly one `PlayerSession`; it owns the shared
/// local range proxy used by all remote media and descriptor playback.
pub struct PlayerSession {
    inner: Arc<Inner>,
    runtime: Mutex<Option<Runtime>>,
}

impl PlayerSession {
    /// Creates a session with default options.
    ///
    /// An app should create exactly one session and reuse it for all playback;
    /// the session owns the shared local proxy. Thread-safe. Blocks while
    /// controller options are applied and the native bridge initializes. No
    /// proxy is started until the first remote source or
    /// descriptor/subtitle operation needs it.
    pub fn new(
        bridge: Arc<dyn MpvBridge>,
        config: PlayerConfig,
        listener: Arc<dyn PlayerListener>,
        cache_dir: PathBuf,
    ) -> Result<Arc<Self>, SessionError> {
        let options = SessionOptions::new(config, cache_dir);
        Self::with_options(bridge, listener, options)
    }

    /// Creates a session with explicit options, including a custom progress
    /// store and clock.
    ///
    /// Thread-safe; blocks like [`Self::new`].
    pub fn with_options(
        bridge: Arc<dyn MpvBridge>,
        listener: Arc<dyn PlayerListener>,
        options: SessionOptions,
    ) -> Result<Arc<Self>, SessionError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("velox-session-rt")
            .build()
            .map_err(|e| SessionError::Io(format!("create runtime: {e}")))?;
        let handle = runtime.handle().clone();
        let controller =
            PlaybackController::new(Arc::clone(&bridge), options.player.clone(), listener)?;
        let writer = ProgressWriter::new(Arc::clone(&options.progress_store));
        let inner = Arc::new(Inner {
            bridge,
            controller,
            config: Mutex::new(options.player.clone()),
            options,
            handle,
            proxy: Mutex::new(None),
            http: Mutex::new(None),
            state: Mutex::new(SessionMutable {
                current: None,
                token: None,
                file_id: None,
                open_id: 0,
                load_generation: 0,
                loaded: false,
                completed_written: false,
                health: SourceHealth::Healthy,
                pending_subtitles: Vec::new(),
                subtitle_worker_generation: None,
                external_subtitles: Vec::new(),
                user_subtitle_choice: false,
                audio_track: None,
                subtitle_track: None,
                secondary_subtitle_track: None,
                selected_external_subtitle: None,
                selected_secondary_external_subtitle: None,
                companion_video: None,
                audio_delay_ms: None,
                subtitle_delay_ms: None,
                last_periodic_save: Duration::ZERO,
                closed: false,
            }),
            state_cv: Condvar::new(),
            probe: Mutex::new(ProbeState {
                generation: 0,
                cancel: None,
                closed: false,
            }),
            op_lock: Mutex::new(()),
            writer,
            shutdown: CancellationToken::new(),
            #[cfg(test)]
            test_hooks: Mutex::new(TestHooks::default()),
        });
        Ok(Arc::new(Self {
            inner,
            runtime: Mutex::new(Some(runtime)),
        }))
    }

    fn lock_ops(&self) -> MutexGuard<'_, ()> {
        self.inner
            .op_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn cancel_active_probe(&self) {
        let mut probe = self
            .inner
            .probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cancel) = probe.cancel.take() {
            cancel.cancel();
        }
        probe.generation = probe.generation.wrapping_add(1);
    }

    fn close_probes(&self) {
        let mut probe = self
            .inner
            .probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        probe.closed = true;
        if let Some(cancel) = probe.cancel.take() {
            cancel.cancel();
        }
        probe.generation = probe.generation.wrapping_add(1);
    }

    fn begin_probe(&self) -> Result<(u64, CancellationToken), SessionError> {
        let mut probe = self
            .inner
            .probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if probe.closed {
            return Err(SessionError::Cancelled);
        }
        if let Some(cancel) = probe.cancel.take() {
            cancel.cancel();
        }
        probe.generation = probe.generation.wrapping_add(1);
        let generation = probe.generation;
        let cancel = CancellationToken::new();
        probe.cancel = Some(cancel.clone());
        Ok((generation, cancel))
    }

    fn probe_is_current(&self, generation: u64) -> bool {
        self.inner
            .probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .generation
            == generation
    }

    fn finish_probe(&self, generation: u64) {
        let mut probe = self
            .inner
            .probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if probe.generation == generation {
            probe.cancel.take();
        }
    }

    fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.inner.handle.block_on(future)
    }

    /// Returns the current state snapshot. Non-blocking.
    pub fn state(&self) -> PlayerState {
        self.inner
            .controller
            .state()
            .unwrap_or_else(|_| PlayerState::default())
    }

    /// Updates player configuration. Thread-safe; blocks on bridge property
    /// writes.
    pub fn update_config(&self, config: PlayerConfig) -> Result<(), SessionError> {
        self.inner.controller.update_config(config.clone())?;
        *self
            .inner
            .config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
        Ok(())
    }

    /// Reads an arbitrary mpv property. Thread-safe; blocks on the bridge.
    pub fn get_property_string(&self, name: &str) -> Result<Option<String>, SessionError> {
        Ok(self.inner.controller.get_property_string(name)?)
    }

    /// Opens an absolute local path directly in mpv without the proxy.
    ///
    /// Like every `open_*` method, returns the new `open_id` carried by the
    /// states and positions published for this media.
    ///
    /// Thread-safe. Blocks only while calling the bridge's `loadfile`;
    /// companion subtitles are scanned and added in the background after the
    /// file loads. Does not block on listener callbacks.
    pub fn open_local(
        &self,
        path: impl Into<PathBuf>,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        self.cancel_active_probe();
        let path = path.into();
        if !path.is_absolute() {
            return Err(SessionError::InvalidArgument {
                field: "path",
                reason: "local path must be absolute".into(),
            });
        }
        let _op = self.lock_ops();
        self.check_open()?;
        let url = path.to_string_lossy().into_owned();
        let media = CurrentMedia::LocalPath(path.clone(), None);
        self.open_internal(media, url, request, Some(path))
    }

    /// Opens a media source through the shared proxy.
    ///
    /// Thread-safe. Blocks while starting the proxy (first use) and calling
    /// `loadfile`.
    pub fn open_source(
        &self,
        source: Arc<dyn MediaSource>,
        filename: impl Into<String>,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        self.cancel_active_probe();
        let _op = self.lock_ops();
        self.check_open()?;
        let filename = filename.into();
        let (token, url) = self.register_proxy_source(source, &filename)?;
        let media = CurrentMedia::Proxy {
            token: token.to_string(),
            playing: None,
        };
        self.open_internal(media, url, request, None)
    }

    /// Opens an HTTP(S) URL through `HttpMediaSource` and the shared proxy.
    ///
    /// The network probe runs outside the operation lock and can be cancelled
    /// by any later open, stop, or close. A superseded open returns
    /// [`SessionError::Cancelled`].
    pub fn open_url(&self, url: &str, request: OpenRequest) -> Result<u64, SessionError> {
        self.cancel_active_probe();
        let parsed = HttpClient::parse_url(url)?;
        let filename = parsed
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .filter(|name| !name.is_empty())
            .unwrap_or("media")
            .to_string();
        self.check_open()?;
        let (probe_generation, cancel) = self.begin_probe()?;
        #[cfg(test)]
        self.inner.run_open_before_probe_hook();
        let client = self.http_client()?;
        let probe = self.block_on(async {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                result = client.open_media_source(url) => result.map_err(SessionError::Protocol),
            }
        });
        let source = match probe {
            Ok(source) => source,
            Err(error) => {
                self.finish_probe(probe_generation);
                return Err(error);
            }
        };
        let _op = self.lock_ops();
        if !self.probe_is_current(probe_generation) {
            self.finish_probe(probe_generation);
            return Err(SessionError::Cancelled);
        }
        self.finish_probe(probe_generation);
        self.check_open()?;
        let source: Arc<dyn MediaSource> = Arc::new(source);
        let (token, proxy_url) = self.register_proxy_source(source, &filename)?;
        let media = CurrentMedia::Proxy {
            token,
            playing: None,
        };
        self.open_internal(media, proxy_url, request, None)
    }

    /// Opens an owned file descriptor on Unix. Each load duplicates the
    /// descriptor and passes `fdclose://<n>` so retries can reopen it.
    ///
    /// Thread-safe. On non-Unix returns [`SessionError::Unsupported`]. Blocks
    /// while validating and calling `loadfile`.
    pub fn open_fd(&self, fd: i32, request: OpenRequest) -> Result<u64, SessionError> {
        self.cancel_active_probe();
        #[cfg(unix)]
        {
            use std::os::unix::io::{FromRawFd, OwnedFd};
            let owned = unsafe { OwnedFd::from_raw_fd(fd) };
            let duplicate = owned
                .try_clone()
                .map_err(|e| SessionError::InvalidArgument {
                    field: "fd",
                    reason: format!("cannot duplicate descriptor: {e}"),
                })?;
            let meta =
                File::from(duplicate)
                    .metadata()
                    .map_err(|e| SessionError::InvalidArgument {
                        field: "fd",
                        reason: format!("cannot stat descriptor: {e}"),
                    })?;
            if !meta.file_type().is_file() {
                return Err(SessionError::InvalidArgument {
                    field: "fd",
                    reason: "descriptor is not a regular file".into(),
                });
            }
            let _op = self.lock_ops();
            self.check_open()?;
            let media = CurrentMedia::Fd(owned);
            self.open_internal_fd(media, request)
        }
        #[cfg(not(unix))]
        {
            let _ = (fd, request);
            Err(SessionError::Unsupported {
                feature: "file descriptor playback".into(),
            })
        }
    }

    /// Opens media from a [`MediaLocation`].
    ///
    /// Thread-safe; blocking rules match the concrete variant.
    pub fn open(&self, location: MediaLocation, request: OpenRequest) -> Result<u64, SessionError> {
        match location {
            MediaLocation::LocalPath(path) => self.open_local(path, request),
            MediaLocation::Fd { fd, .. } => self.open_fd(fd, request),
            MediaLocation::Source { source, filename } => {
                self.open_source(source, filename, request)
            }
        }
    }

    fn check_open(&self) -> Result<(), SessionError> {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed {
            return Err(SessionError::Closed);
        }
        Ok(())
    }

    #[cfg(unix)]
    fn open_internal_fd(
        &self,
        media: CurrentMedia,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        let url = self.dup_fd_url(&media)?;
        self.open_internal_with_url(media, url, request, None, true)
    }

    #[cfg(unix)]
    fn dup_fd_url(&self, media: &CurrentMedia) -> Result<String, SessionError> {
        #[cfg(unix)]
        {
            use std::os::unix::io::IntoRawFd;
            match media {
                CurrentMedia::Fd(owned) => {
                    let duplicate = owned.try_clone().map_err(|e| {
                        SessionError::Io(format!("duplicate media descriptor: {e}"))
                    })?;
                    let raw = duplicate.into_raw_fd();
                    Ok(format!("fdclose://{raw}"))
                }
                _ => Err(SessionError::InvalidState("not a descriptor".into())),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = media;
            Err(SessionError::Unsupported {
                feature: "file descriptor playback".into(),
            })
        }
    }

    fn open_internal(
        &self,
        media: CurrentMedia,
        url: String,
        request: OpenRequest,
        companion_video: Option<PathBuf>,
    ) -> Result<u64, SessionError> {
        self.open_internal_with_url(media, url, request, companion_video, false)
    }

    fn open_internal_with_url(
        &self,
        media: CurrentMedia,
        url: String,
        request: OpenRequest,
        companion_video: Option<PathBuf>,
        fd_already_duplicated: bool,
    ) -> Result<u64, SessionError> {
        let new_token = media.token().map(str::to_string);
        let _ = self.submit_current_progress(false);
        let start_ms = self.resolve_start(&request);
        let (generation, open_id, old_media, old_token) = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.open_id = state.open_id.wrapping_add(1);
            state.load_generation = state.load_generation.wrapping_add(1);
            state.pending_subtitles.clear();
            state.subtitle_worker_generation = None;
            state.external_subtitles.clear();
            state.companion_video = companion_video.clone();
            state.user_subtitle_choice = false;
            state.audio_track = None;
            state.subtitle_track = None;
            state.secondary_subtitle_track = None;
            state.selected_external_subtitle = None;
            state.selected_secondary_external_subtitle = None;
            state.audio_delay_ms = None;
            state.subtitle_delay_ms = None;
            let old_media = state.current.replace(media);
            let old_token = std::mem::replace(&mut state.token, new_token.clone());
            state.file_id = request.file_id;
            state.loaded = false;
            state.completed_written = false;
            state.health = SourceHealth::Healthy;
            state.last_periodic_save = self.inner.options.clock.now();
            let generation = state.load_generation;
            (generation, state.open_id, old_media, old_token)
        };
        self.inner.state_cv.notify_all();
        let title = request.title.as_deref().unwrap_or("");
        let _ = self
            .inner
            .bridge
            .set_property_string("force-media-title", title);

        // For descriptors the URL already holds an owned duplicate. On bridge
        // failure the duplicate must be closed explicitly.
        let duplicated_fd = if fd_already_duplicated {
            url.strip_prefix("fdclose://")
                .and_then(|rest| rest.parse::<i32>().ok())
        } else {
            None
        };
        let load = LoadRequest {
            url: url.clone(),
            start_position_ms: start_ms,
            paused: request.paused,
        };
        let result = self.inner.controller.load_with_options(&load, &[], open_id);
        match result {
            Ok(()) => {
                if let Some(old_token) = old_token {
                    if Some(old_token.as_str()) != new_token.as_deref() {
                        self.unregister_token(&old_token);
                    }
                }
                drop(old_media);
                if let Some(video) = companion_video {
                    self.spawn_subtitle_worker(generation, Some(video), None);
                }
                if let Some(token) = new_token {
                    self.subscribe_health(token, generation);
                }
                #[cfg(test)]
                self.inner.run_open_after_subscribe_hook();
                Ok(open_id)
            }
            Err(error) => {
                #[cfg(unix)]
                if let Some(raw) = duplicated_fd {
                    use std::os::unix::io::FromRawFd;
                    unsafe {
                        drop(std::os::unix::io::OwnedFd::from_raw_fd(raw));
                    }
                }
                let _ = duplicated_fd;
                let (new_media, cleared_token) = {
                    let mut state = self
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if state.load_generation == generation {
                        state.pending_subtitles.clear();
                        state.subtitle_worker_generation = None;
                        state.companion_video = None;
                    }
                    let new_media = if state.load_generation == generation {
                        state.current.take()
                    } else {
                        None
                    };
                    let cleared_token = if state.load_generation == generation {
                        state.token.take()
                    } else {
                        None
                    };
                    state.file_id = None;
                    state.loaded = false;
                    state.health = SourceHealth::Healthy;
                    (new_media, cleared_token)
                };
                self.inner.state_cv.notify_all();
                drop(new_media);
                if let Some(token) = cleared_token.as_deref() {
                    self.unregister_token(token);
                }
                if let Some(old_token) = old_token {
                    self.unregister_token(&old_token);
                }
                if let Some(token) = new_token {
                    if Some(token.as_str()) != cleared_token.as_deref() {
                        self.unregister_token(&token);
                    }
                }
                drop(old_media);
                let _ = self.inner.controller.set_connection(ConnectionState::Ok);
                Err(SessionError::Player(error))
            }
        }
    }

    fn resolve_start(&self, request: &OpenRequest) -> Option<u64> {
        match request.start_at {
            StartAt::Beginning => None,
            StartAt::Position(ms) => Some(ms),
            StartAt::Resume => request.file_id.and_then(|file_id| {
                match self.inner.writer.unwritten_sample(file_id) {
                    // A sample not yet written answers as the store will once
                    // it is: too early or nearly over starts from the beginning.
                    Some(sample) => Some(sample.position_ms).filter(|&position_ms| {
                        !sample.completed
                            && is_in_progress(position_ms, sample.duration_ms.unwrap_or(0))
                    }),
                    None => self.inner.options.progress_store.resume_position(file_id),
                }
            }),
        }
    }

    fn proxy(&self) -> Result<Arc<LocalRangeProxy>, SessionError> {
        if let Some(proxy) = self
            .inner
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return Ok(proxy);
        }
        let started = Arc::new(self.block_on(LocalRangeProxy::start())?);
        let mut guard = self
            .inner
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = guard.clone() {
            return Ok(existing);
        }
        *guard = Some(Arc::clone(&started));
        Ok(started)
    }

    fn http_client(&self) -> Result<Arc<HttpClient>, SessionError> {
        let mut guard = self
            .inner
            .http
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(client) = guard.clone() {
            return Ok(client);
        }
        let client = HttpClient::new(HttpConfig::default())?;
        *guard = Some(Arc::clone(&client));
        Ok(client)
    }

    fn register_proxy_source(
        &self,
        source: Arc<dyn MediaSource>,
        filename: &str,
    ) -> Result<(String, String), SessionError> {
        let proxy = self.proxy()?;
        let config = self.inner.options.read_ahead;
        let (token, url) =
            self.block_on(proxy.register_source_with_filename(source, config, filename));
        Ok((token, url))
    }

    fn unregister_token(&self, token: &str) {
        let proxy = self
            .inner
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(proxy) = proxy {
            self.block_on(proxy.unregister_source(token));
        }
    }

    fn subscribe_health(&self, token: String, generation: u64) {
        let proxy = self
            .inner
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(proxy) = proxy else {
            return;
        };
        let Some(mut rx) = proxy.subscribe_health(&token) else {
            return;
        };
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        let shutdown = self.inner.shutdown.clone();
        // Dispatch listener callbacks on an ordinary thread so callbacks can
        // call session methods that block on this session's runtime.
        let (tx, rx_updates) = std::sync::mpsc::channel::<SourceHealth>();
        let token_for_thread = token.clone();
        let _ = std::thread::Builder::new()
            .name("velox-health".into())
            .spawn(move || {
                for health in rx_updates {
                    apply_health_update(&weak, &token_for_thread, generation, health);
                }
            });
        self.inner.handle.spawn(async move {
            let initial = rx.borrow_and_update().clone();
            if tx.send(initial).is_err() {
                return;
            }
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => break,
                    changed = rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let health = rx.borrow_and_update().clone();
                        if tx.send(health).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }

    fn source_unhealthy(&self) -> (bool, Option<String>, String) {
        let (token, cached) = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (state.token.clone(), state.health.clone())
        };
        let health = token
            .and_then(|token| {
                self.inner
                    .proxy
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone()
                    .and_then(|proxy| proxy.health(&token))
            })
            .unwrap_or(cached);
        match health {
            SourceHealth::Healthy => (false, None, String::new()),
            SourceHealth::Reconnecting { .. } => (
                true,
                Some("reconnecting".into()),
                "source connection lost".into(),
            ),
            SourceHealth::Failed { category, message } => {
                (true, Some(format!("{category:?}")), message)
            }
        }
    }

    fn connection_for_health(&self, health: &SourceHealth) -> ConnectionState {
        match health {
            SourceHealth::Healthy => ConnectionState::Ok,
            SourceHealth::Reconnecting { attempts, .. } => ConnectionState::Reconnecting {
                attempts: *attempts,
                buffered_left_ms: buffered_left_ms(&self.state()),
            },
            SourceHealth::Failed { category, message } => ConnectionState::Lost {
                category: map_category(*category),
                message: message.clone(),
            },
        }
    }

    fn refresh_reconnecting_buffered(&self) {
        let (health, generation, open_id) = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !matches!(state.health, SourceHealth::Reconnecting { .. }) {
                return;
            }
            (state.health.clone(), state.load_generation, state.open_id)
        };
        let connection = self.connection_for_health(&health);
        if self.state().connection != connection {
            self.inner
                .set_connection_for_load(generation, open_id, connection);
        }
    }

    fn submit_current_progress(&self, skip_if_seeking: bool) -> Option<u64> {
        self.inner.sample_progress(None, skip_if_seeking)
    }

    fn wait_for_last_write(&self) {
        let seq = self.inner.writer.latest_seq();
        if seq > 0 {
            let _ = self
                .inner
                .writer
                .wait_until(seq, self.inner.options.flush_timeout);
        }
    }

    /// Adds an external subtitle, converting non-UTF-8 text to UTF-8 under the
    /// cache directory. Thread-safe; blocks on file I/O and the bridge command.
    pub fn add_subtitle(
        &self,
        location: SubtitleLocation,
        title: Option<String>,
        lang: Option<String>,
        select: bool,
    ) -> Result<(), SessionError> {
        let (prepared, display_name) = match location {
            SubtitleLocation::LocalPath(path) => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string);
                (PreparedSubtitleLocation::LocalPath(path), name)
            }
            SubtitleLocation::Fd { fd, filename } => {
                #[cfg(unix)]
                {
                    use std::os::unix::io::{FromRawFd, OwnedFd};
                    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
                    let display = filename.clone();
                    (
                        PreparedSubtitleLocation::Fd {
                            file: File::from(owned),
                            filename,
                        },
                        display,
                    )
                }
                #[cfg(not(unix))]
                {
                    let _ = (fd, filename);
                    return Err(SessionError::Unsupported {
                        feature: "subtitle descriptors".into(),
                    });
                }
            }
            SubtitleLocation::Source { source, filename } => {
                let display = Some(filename.clone());
                (
                    PreparedSubtitleLocation::Source { source, filename },
                    display,
                )
            }
        };
        let generation = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.closed {
                return Err(SessionError::Closed);
            }
            if state.current.is_none() {
                return Err(SessionError::InvalidState(
                    "no media has been opened".into(),
                ));
            }
            state.load_generation
        };
        #[cfg(test)]
        self.inner.run_add_subtitle_check_hook();
        let mpv_path = self.prepare_subtitle_location(prepared)?;
        let (inferred_lang, inferred_title) = display_name
            .as_deref()
            .map(infer_subtitle_metadata)
            .unwrap_or((None, String::new()));
        let title = match title {
            Some(value) if !value.trim().is_empty() => value,
            _ => inferred_title,
        };
        let lang = match lang {
            Some(value) if !value.trim().is_empty() => value,
            _ => inferred_lang.unwrap_or_default(),
        };
        let descriptor = SubtitleDescriptor {
            sort_name: mpv_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_lowercase(),
            mpv_path,
            title,
            language: if lang.trim().is_empty() {
                None
            } else {
                let normalized = normalize_language_preference(&lang);
                if normalized.is_empty() {
                    None
                } else {
                    Some(normalized)
                }
            },
            lang,
            forced: false,
            default: false,
            same_name_without_language: false,
            companion: false,
        };
        let _op = self.lock_ops();
        enum Decision {
            Immediate { generation: u64 },
            Queued { generation: u64, spawn_worker: bool },
        }
        let decision = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.closed || state.load_generation != generation {
                return Err(SessionError::Cancelled);
            }
            if state.current.is_none() {
                return Err(SessionError::InvalidState(
                    "no media has been opened".into(),
                ));
            }
            if state.loaded {
                Decision::Immediate { generation }
            } else {
                state.pending_subtitles.push(PendingSubtitle {
                    generation,
                    descriptor: descriptor.clone(),
                    select: SubtitleSelect::Explicit(select),
                });
                let spawn_worker = state.subtitle_worker_generation != Some(generation);
                if spawn_worker {
                    state.subtitle_worker_generation = Some(generation);
                }
                self.inner.state_cv.notify_all();
                Decision::Queued {
                    generation,
                    spawn_worker,
                }
            }
        };
        match decision {
            Decision::Immediate { generation } => {
                let path = descriptor.mpv_path.to_string_lossy();
                self.inner.controller.add_external_subtitle(
                    &path,
                    &descriptor.title,
                    &descriptor.lang,
                    select,
                )?;
                let selected_path = descriptor.mpv_path.to_string_lossy().into_owned();
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if !state.closed && state.load_generation == generation {
                    state.external_subtitles.push(descriptor);
                    if select {
                        state.selected_external_subtitle = Some(selected_path);
                        state.subtitle_track = Some(None);
                        state.user_subtitle_choice = true;
                    }
                }
                Ok(())
            }
            Decision::Queued {
                generation,
                spawn_worker,
            } => {
                if spawn_worker {
                    self.spawn_subtitle_worker_after_mark(generation, None, None);
                }
                Ok(())
            }
        }
    }

    fn prepare_subtitle_location(
        &self,
        location: PreparedSubtitleLocation,
    ) -> Result<PathBuf, SessionError> {
        match location {
            PreparedSubtitleLocation::LocalPath(path) => prepare_local_subtitle(
                &path,
                &self.inner.options.cache_dir,
                self.inner.options.cache_limit_bytes,
            ),
            #[cfg(unix)]
            PreparedSubtitleLocation::Fd { file, filename } => {
                let mut file = file;
                let display = filename
                    .as_deref()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or("subtitle.srt");
                let ext = Path::new(display)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.to_string())
                    .unwrap_or_else(|| "srt".into());
                let limit = subtitle_read_limit(&ext);
                let mut bytes = Vec::new();
                file.by_ref()
                    .take(limit + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| SessionError::Io(format!("read subtitle fd: {e}")))?;
                if bytes.len() as u64 > limit {
                    return Err(SessionError::SubtitleTooLarge { limit });
                }
                prepare_subtitle_bytes_with_hint(
                    &bytes,
                    &ext,
                    Some(display),
                    &self.inner.options.cache_dir,
                    self.inner.options.cache_limit_bytes,
                )
            }
            PreparedSubtitleLocation::Source { source, filename } => {
                let ext = Path::new(&filename)
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("srt")
                    .to_string();
                let limit = subtitle_read_limit(&ext);
                let bytes = self.block_on(read_source_all(source, limit))?;
                prepare_subtitle_bytes_with_hint(
                    &bytes,
                    &ext,
                    Some(&filename),
                    &self.inner.options.cache_dir,
                    self.inner.options.cache_limit_bytes,
                )
            }
        }
    }

    fn spawn_subtitle_worker(
        &self,
        generation: u64,
        video: Option<PathBuf>,
        restore: Option<(ReloadRestore, Vec<SubtitleDescriptor>)>,
    ) {
        let should_spawn = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.closed || state.load_generation != generation {
                false
            } else {
                state.subtitle_worker_generation = Some(generation);
                true
            }
        };
        if should_spawn {
            self.spawn_subtitle_worker_after_mark(generation, video, restore);
        }
    }

    fn spawn_subtitle_worker_after_mark(
        &self,
        generation: u64,
        video: Option<PathBuf>,
        restore: Option<(ReloadRestore, Vec<SubtitleDescriptor>)>,
    ) {
        let weak = Arc::downgrade(&self.inner);
        let _ = std::thread::Builder::new()
            .name("velox-subs".into())
            .spawn(move || subtitle_worker(weak, generation, video, restore));
    }

    /// Reopens the current media at the saved position. Thread-safe; blocks on
    /// the bridge when a reload is required.
    pub fn retry(&self) -> Result<(), SessionError> {
        let _op = self.lock_ops();
        self.check_open()?;
        let token = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.token.clone()
        };
        if let Some(token) = token {
            if let Some(proxy) = self
                .inner
                .proxy
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
            {
                proxy.retry_now(&token);
            }
        }
        let state_snapshot = self.state();
        if !matches!(
            state_snapshot.status,
            PlaybackStatus::Error | PlaybackStatus::Ended
        ) {
            return Ok(());
        }
        let position = state_snapshot.position_ms;
        let paused = state_snapshot.paused;
        self.reload_current(position, paused)
    }

    fn build_reload_restore(&self) -> (ReloadRestore, Vec<SubtitleDescriptor>) {
        let full = self.state();
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let remembered: Vec<SubtitleDescriptor> = state
            .external_subtitles
            .iter()
            .filter(|descriptor| !descriptor.companion)
            .cloned()
            .collect();
        let mut selected_external = state.selected_external_subtitle.clone();
        let audio_track_id = state.audio_track.or(full.active_audio_track_id);
        let mut subtitle_track_id = state.subtitle_track;
        if selected_external.is_none() && state.subtitle_track.is_none() {
            if let Some(id) = full.active_subtitle_track_id {
                if let Some(track) = full.tracks.iter().find(|track| track.id == id) {
                    if track.is_external {
                        selected_external = track.external_filename.clone();
                        subtitle_track_id = Some(None);
                    } else {
                        subtitle_track_id = Some(Some(id));
                    }
                }
            }
        }
        if selected_external.is_some() {
            subtitle_track_id = Some(None);
        }
        let mut selected_secondary_external = state.selected_secondary_external_subtitle.clone();
        let mut secondary_track_id = if selected_secondary_external.is_some() {
            Some(None)
        } else {
            match state.secondary_subtitle_track {
                Some(value) => Some(value),
                None => full.secondary_subtitle_track_id.map(Some),
            }
        };
        if selected_secondary_external.is_none() && state.secondary_subtitle_track.is_none() {
            if let Some(id) = full.secondary_subtitle_track_id {
                if let Some(track) = full.tracks.iter().find(|track| track.id == id) {
                    if track.is_external {
                        selected_secondary_external = track.external_filename.clone();
                        secondary_track_id = Some(None);
                    } else {
                        secondary_track_id = Some(Some(id));
                    }
                }
            }
        }
        let restore = ReloadRestore {
            audio_track_id,
            subtitle_track_id,
            secondary_track_id,
            selected_external_filename: selected_external,
            selected_secondary_external_filename: selected_secondary_external,
            audio_delay_ms: state.audio_delay_ms.unwrap_or(full.audio_delay_ms),
            subtitle_delay_ms: state.subtitle_delay_ms.unwrap_or(full.subtitle_delay_ms),
        };
        (restore, remembered)
    }

    pub(crate) fn reload_current(
        &self,
        position_ms: u64,
        paused: bool,
    ) -> Result<(), SessionError> {
        let current = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match &state.current {
                // Only the address is copied; the hold stays with the state.
                Some(CurrentMedia::LocalPath(path, _)) => {
                    Some(CurrentMedia::LocalPath(path.clone(), None))
                }
                Some(CurrentMedia::Proxy { token, .. }) => Some(CurrentMedia::Proxy {
                    token: token.clone(),
                    playing: None,
                }),
                #[cfg(unix)]
                Some(CurrentMedia::Fd(owned)) => {
                    let duplicate = owned.try_clone().map_err(|e| {
                        SessionError::Io(format!("duplicate media descriptor: {e}"))
                    })?;
                    Some(CurrentMedia::Fd(duplicate))
                }
                None => None,
            }
        };
        let Some(current) = current else {
            return Err(SessionError::InvalidState(
                "no current media to reload".into(),
            ));
        };
        let (restore, remembered) = self.build_reload_restore();
        let url = match &current {
            CurrentMedia::LocalPath(path, _) => path.to_string_lossy().into_owned(),
            CurrentMedia::Proxy { token, .. } => self
                .proxy_url_for(token)
                .ok_or_else(|| SessionError::InvalidState("proxy registration missing".into()))?,
            #[cfg(unix)]
            CurrentMedia::Fd(owned) => {
                use std::os::unix::io::IntoRawFd;
                let duplicate = owned
                    .try_clone()
                    .map_err(|e| SessionError::Io(format!("duplicate media descriptor: {e}")))?;
                format!("fdclose://{}", duplicate.into_raw_fd())
            }
        };
        let duplicated_fd = url
            .strip_prefix("fdclose://")
            .and_then(|rest| rest.parse::<i32>().ok());
        let mut options: Vec<(String, String)> = Vec::new();
        if let Some(aid) = restore.audio_track_id {
            options.push(("aid".into(), aid.to_string()));
        }
        match restore.subtitle_track_id {
            Some(Some(id)) => options.push(("sid".into(), id.to_string())),
            Some(None) => options.push(("sid".into(), "no".into())),
            None => {}
        }
        match restore.secondary_track_id {
            Some(Some(id)) => options.push(("secondary-sid".into(), id.to_string())),
            Some(None) => options.push(("secondary-sid".into(), "no".into())),
            None => {}
        }
        options.push((
            "audio-delay".into(),
            format!("{:.3}", restore.audio_delay_ms as f64 / 1000.0),
        ));
        options.push((
            "sub-delay".into(),
            format!("{:.3}", restore.subtitle_delay_ms as f64 / 1000.0),
        ));
        let token = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.token.clone()
        };
        // Events still in flight for the replaced load must not reach the new one.
        self.inner.controller.discard_pending_events();
        let (generation, open_id, companion_video) = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.load_generation = state.load_generation.wrapping_add(1);
            state.loaded = false;
            state.completed_written = false;
            state.pending_subtitles.clear();
            state.subtitle_worker_generation = None;
            state
                .external_subtitles
                .retain(|descriptor| !descriptor.companion);
            state.user_subtitle_choice = false;
            state.last_periodic_save = self.inner.options.clock.now();
            (
                state.load_generation,
                state.open_id,
                state.companion_video.clone(),
            )
        };
        self.inner.state_cv.notify_all();
        let result = self.inner.controller.load_with_options(
            &LoadRequest {
                url,
                start_position_ms: Some(position_ms),
                paused,
            },
            &options,
            open_id,
        );
        self.set_playing(generation, result.is_ok());
        match result {
            Ok(()) => {
                if let Some(token) = token {
                    self.subscribe_health(token, generation);
                }
                self.spawn_subtitle_worker(
                    generation,
                    companion_video,
                    Some((restore, remembered)),
                );
                Ok(())
            }
            Err(error) => {
                #[cfg(unix)]
                if let Some(raw) = duplicated_fd {
                    use std::os::unix::io::FromRawFd;
                    unsafe {
                        drop(std::os::unix::io::OwnedFd::from_raw_fd(raw));
                    }
                }
                let _ = duplicated_fd;
                Err(SessionError::Player(error))
            }
        }
    }

    /// Takes or gives up the current media's playing mark, unless other media
    /// has been loaded since `generation`.
    fn set_playing(&self, generation: u64, playing: bool) {
        let released = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.load_generation != generation {
                return;
            }
            match &mut state.current {
                Some(CurrentMedia::Proxy {
                    playing: Some(mark),
                    ..
                }) => mark.set(playing),
                _ => None,
            }
        };
        drop(released);
    }

    fn proxy_url_for(&self, token: &str) -> Option<String> {
        let proxy = self
            .inner
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()?;
        proxy.url_for(token)
    }

    /// On app foreground, rebinds the proxy if needed and reloads the current
    /// remote media at the same position and paused state if the port changed.
    ///
    /// Thread-safe. Does nothing when playback is not using the proxy. Blocks
    /// on the listener probe and, after a rebound, `loadfile`.
    pub fn on_foreground(&self) -> Result<(), SessionError> {
        let _op = self.lock_ops();
        self.check_open()?;
        let token = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.token.clone()
        };
        if token.is_none() {
            return Ok(());
        }
        let Some(proxy) = self
            .inner
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        else {
            return Ok(());
        };
        let status = self.block_on(proxy.ensure_alive())?;
        if let ProxyAddrStatus::Rebound(_) = status {
            let state = self.state();
            self.reload_current(state.position_ms, state.paused)?;
        }
        Ok(())
    }

    /// Tells the proxy that the network changed so retries skip their backoff.
    /// Non-blocking.
    pub fn on_network_changed(&self) {
        let token = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.token.clone()
        };
        if let Some(token) = token {
            if let Some(proxy) = self
                .inner
                .proxy
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
            {
                proxy.retry_now(&token);
            }
        }
    }

    /// Saves the current progress and waits up to two seconds for the write.
    /// Thread-safe; does not block on the bridge.
    pub fn flush(&self) -> Result<(), SessionError> {
        let _op = self.lock_ops();
        if self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .closed
        {
            return Err(SessionError::Closed);
        }
        let _ = self.submit_current_progress(false);
        self.wait_for_last_write();
        Ok(())
    }

    /// Saves progress when the app enters the background without waiting for
    /// the background writer. Thread-safe; does not block on the bridge.
    pub fn on_background(&self) -> Result<(), SessionError> {
        self.check_open()?;
        let _ = self.submit_current_progress(false);
        Ok(())
    }

    /// Stops playback, unregisters the current proxy token, saves progress, and
    /// waits up to two seconds for the final write.
    ///
    /// Thread-safe; blocks on the bridge's stop command.
    pub fn stop(&self) -> Result<(), SessionError> {
        // Before the lock, so an open still in line cannot slip in first.
        self.cancel_active_probe();
        let _op = self.lock_ops();
        self.stop_locked()
    }

    fn stop_locked(&self) -> Result<(), SessionError> {
        self.cancel_active_probe();
        if self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .closed
        {
            return Err(SessionError::Closed);
        }
        let _ = self.submit_current_progress(false);
        self.inner.controller.stop()?;
        let (old_media, old_token) = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.load_generation = state.load_generation.wrapping_add(1);
            state.loaded = false;
            state.completed_written = false;
            state.pending_subtitles.clear();
            state.subtitle_worker_generation = None;
            state.external_subtitles.clear();
            state.selected_secondary_external_subtitle = None;
            state.companion_video = None;
            let old_media = state.current.take();
            let old_token = state.token.take();
            state.file_id = None;
            state.health = SourceHealth::Healthy;
            (old_media, old_token)
        };
        self.inner.state_cv.notify_all();
        if let Some(token) = old_token {
            self.unregister_token(&token);
        }
        drop(old_media);
        let _ = self.inner.controller.set_connection(ConnectionState::Ok);
        self.wait_for_last_write();
        Ok(())
    }

    /// Closes the session, stopping playback, saving the last progress sample,
    /// shutting down the proxy, and joining background workers when they finish
    /// within the flush timeout. Idempotent; thread-safe.
    pub fn close(&self) -> Result<(), SessionError> {
        self.cancel_active_probe();
        let _op = self.lock_ops();
        self.close_locked()
    }

    fn close_locked(&self) -> Result<(), SessionError> {
        self.close_probes();
        if self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .closed
        {
            return Ok(());
        }
        let _ = self.submit_current_progress(false);
        let _ = self.inner.controller.stop();
        let (old_media, old_token) = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.closed = true;
            state.loaded = false;
            state.completed_written = false;
            state.load_generation = state.load_generation.wrapping_add(1);
            state.pending_subtitles.clear();
            state.subtitle_worker_generation = None;
            state.external_subtitles.clear();
            state.selected_secondary_external_subtitle = None;
            state.companion_video = None;
            let old_media = state.current.take();
            let old_token = state.token.take();
            state.file_id = None;
            state.health = SourceHealth::Healthy;
            (old_media, old_token)
        };
        self.inner.state_cv.notify_all();
        if let Some(token) = old_token {
            self.unregister_token(&token);
        }
        drop(old_media);
        let _ = self.inner.controller.set_connection(ConnectionState::Ok);
        self.inner.shutdown.cancel();
        if let Some(proxy) = self
            .inner
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            proxy.shutdown();
        }
        self.inner.writer.shutdown(self.inner.options.flush_timeout);
        if let Some(runtime) = self
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            runtime.shutdown_background();
        }
        Ok(())
    }

    /// Starts or resumes playback. Thread-safe; blocks on bridge calls.
    pub fn play(&self) -> Result<(), SessionError> {
        self.check_open()?;
        Ok(self.inner.controller.play()?)
    }

    /// Pauses playback and saves progress. Thread-safe; blocks on the bridge
    /// property write.
    pub fn pause(&self) -> Result<(), SessionError> {
        self.check_open()?;
        self.inner.controller.pause()?;
        let state = self.state();
        if !state.seeking && state.status == PlaybackStatus::Paused {
            let _ = self.submit_current_progress(true);
        }
        Ok(())
    }

    /// Toggles play/pause. Thread-safe; blocks on bridge calls.
    pub fn toggle_play_pause(&self) -> Result<(), SessionError> {
        self.check_open()?;
        Ok(self.inner.controller.toggle_play_pause()?)
    }

    /// Seeks to an absolute position. Thread-safe; blocks on the bridge.
    pub fn seek_to(&self, position_ms: u64, mode: SeekMode) -> Result<(), SessionError> {
        self.check_open()?;
        Ok(self.inner.controller.seek_to(position_ms, mode)?)
    }

    /// Seeks relative to the current position. Thread-safe; blocks on the
    /// bridge.
    pub fn seek_relative(&self, delta_ms: i64, mode: SeekMode) -> Result<(), SessionError> {
        self.check_open()?;
        Ok(self.inner.controller.seek_relative(delta_ms, mode)?)
    }

    pub fn set_speed(&self, speed: f64) -> Result<(), SessionError> {
        self.check_open()?;
        Ok(self.inner.controller.set_speed(speed)?)
    }

    pub fn set_volume(&self, volume: f64) -> Result<(), SessionError> {
        self.check_open()?;
        Ok(self.inner.controller.set_volume(volume)?)
    }

    pub fn set_muted(&self, muted: bool) -> Result<(), SessionError> {
        self.check_open()?;
        Ok(self.inner.controller.set_muted(muted)?)
    }

    pub fn select_audio_track(&self, track_id: i64) -> Result<(), SessionError> {
        self.check_open()?;
        self.inner.controller.select_audio_track(track_id)?;
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .audio_track = Some(track_id);
        Ok(())
    }

    pub fn select_subtitle_track(&self, track_id: Option<i64>) -> Result<(), SessionError> {
        self.check_open()?;
        self.inner.controller.select_subtitle_track(track_id)?;
        let external_filename =
            track_id.and_then(|id| self.external_filename_for_track_id(id, false));
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.subtitle_track = Some(track_id);
        state.selected_external_subtitle = external_filename;
        state.user_subtitle_choice = true;
        Ok(())
    }

    fn external_filename_for_track_id(
        &self,
        track_id: i64,
        include_secondary: bool,
    ) -> Option<String> {
        let tracks = self.inner.controller.read_track_list().unwrap_or_default();
        tracks
            .into_iter()
            .filter(|track| {
                track.track_type == TrackType::Subtitle
                    && track.is_external
                    && (include_secondary || track.subtitle_role != Some(SubtitleRole::Secondary))
            })
            .find(|track| track.id == track_id)
            .and_then(|track| track.external_filename)
    }

    pub fn select_secondary_subtitle(&self, track_id: Option<i64>) -> Result<(), SessionError> {
        self.check_open()?;
        self.inner.controller.select_secondary_subtitle(track_id)?;
        let external_filename =
            track_id.and_then(|id| self.external_filename_for_track_id(id, true));
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.secondary_subtitle_track = Some(track_id);
        state.selected_secondary_external_subtitle = external_filename;
        state.user_subtitle_choice = true;
        Ok(())
    }

    pub fn set_audio_delay(&self, delay_ms: i64) -> Result<(), SessionError> {
        self.check_open()?;
        self.inner.controller.set_audio_delay(delay_ms)?;
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .audio_delay_ms = Some(delay_ms);
        Ok(())
    }

    pub fn set_subtitle_delay(&self, delay_ms: i64) -> Result<(), SessionError> {
        self.check_open()?;
        self.inner.controller.set_subtitle_delay(delay_ms)?;
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .subtitle_delay_ms = Some(delay_ms);
        Ok(())
    }

    pub fn seek_to_chapter(&self, index: u32) -> Result<(), SessionError> {
        self.check_open()?;
        Ok(self.inner.controller.seek_to_chapter(index)?)
    }

    /// Forwards a property change from the native event thread. Runs listener
    /// callbacks on the calling thread without holding session locks.
    pub fn on_property_changed(
        &self,
        name: &str,
        value: PropertyValue,
    ) -> Result<(), SessionError> {
        let generation = self.inner.load_generation();
        let before = self.inner.controller.snapshot()?;
        self.inner.controller.on_property_changed(name, value)?;
        let after = self.inner.controller.snapshot()?;
        if before.status != after.status {
            self.set_playing(generation, can_play(after.status));
        }
        match name {
            "time-pos" => {
                self.refresh_reconnecting_buffered();
                if after.status == PlaybackStatus::Playing && !after.seeking {
                    let now = self.inner.options.clock.now();
                    let last = self
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .last_periodic_save;
                    if now.saturating_sub(last) >= self.inner.options.progress_interval {
                        let _ = self.submit_current_progress(true);
                        let mut state = self
                            .inner
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.last_periodic_save = now;
                    }
                }
            }
            "demuxer-cache-time" => {
                self.refresh_reconnecting_buffered();
            }
            "pause" => {
                if !before.paused && after.paused && !after.seeking {
                    let _ = self.submit_current_progress(true);
                }
            }
            "eof-reached"
                if (before.status != PlaybackStatus::Ended
                    && after.status == PlaybackStatus::Ended)
                    || (before.status != PlaybackStatus::Error
                        && after.status == PlaybackStatus::Error) =>
            {
                let _ = self.submit_current_progress(false);
            }
            _ => {}
        }
        Ok(())
    }

    /// Forwards an mpv event from the native event thread. Runs listener
    /// callbacks on the calling thread without holding session locks.
    pub fn on_event(&self, event: PlayerEvent) -> Result<(), SessionError> {
        let before = self.state();
        let generation_before = self.inner.load_generation();
        let event = match event {
            PlayerEvent::EndFile {
                entry_id,
                reason: EndFileReason::Eof,
                ..
            } => {
                let (unhealthy, _, _) = self.source_unhealthy();
                if unhealthy && !near_end(&before) {
                    PlayerEvent::EndFile {
                        entry_id,
                        reason: EndFileReason::Error,
                        error_code: -13,
                    }
                } else {
                    PlayerEvent::EndFile {
                        entry_id,
                        reason: EndFileReason::Eof,
                        error_code: 0,
                    }
                }
            }
            other => other,
        };
        let event_kind = classify_event(&event);
        self.inner.controller.on_event(event.clone())?;
        let after = self.state();
        if before.status != after.status {
            self.set_playing(generation_before, can_play(after.status));
        }
        match event_kind {
            EventKind::FileLoaded => {
                let loaded_open_id = self.inner.controller.snapshot()?.open_id;
                if before.status == PlaybackStatus::Loading
                    && after.status != PlaybackStatus::Loading
                    && after.status != PlaybackStatus::Idle
                {
                    let mut state = self
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if state.load_generation == generation_before && state.open_id == loaded_open_id
                    {
                        state.loaded = true;
                        state.last_periodic_save = self.inner.options.clock.now();
                        self.inner.state_cv.notify_all();
                    }
                }
            }
            EventKind::PlaybackRestart => {
                if before.seeking && !after.seeking && !after.paused {
                    let _ = self.submit_current_progress(false);
                    let mut state = self
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.last_periodic_save = self.inner.options.clock.now();
                }
            }
            EventKind::EndFileEof => {
                if before.status != PlaybackStatus::Ended {
                    let _ = self.submit_current_progress(false);
                }
            }
            EventKind::EndFileError => {
                let _ = self.submit_current_progress(false);
            }
            EventKind::Other => {}
        }
        Ok(())
    }

    fn shutdown_in_drop(&self) {
        let _op = self.lock_ops();
        let _ = self.close_locked();
    }

    #[cfg(test)]
    pub(crate) fn test_proxy_arc(&self) -> Option<Arc<LocalRangeProxy>> {
        self.inner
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
    pub(crate) fn test_block_on<F: Future>(&self, future: F) -> F::Output {
        self.block_on(future)
    }

    #[cfg(test)]
    pub(crate) fn test_fail_current_health(&self) {
        let (token, generation) = {
            let state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (state.token.clone(), state.load_generation)
        };
        if let Some(token) = token {
            apply_health_update(
                &Arc::downgrade(&self.inner),
                &token,
                generation,
                SourceHealth::Failed {
                    category: ErrorCategory::Unauthorized,
                    message: "injected failure".into(),
                },
            );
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
    pub(crate) fn set_test_open_after_subscribe_hook(
        &self,
        hook: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .open_after_subscribe = hook;
    }
    #[cfg(test)]
    pub(crate) fn set_test_health_before_sample_hook(
        &self,
        hook: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        self.inner
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .health_before_sample = hook;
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
    #[cfg(test)]
    pub(crate) fn test_token(&self) -> Option<String> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .token
            .clone()
    }
}

enum EventKind {
    FileLoaded,
    PlaybackRestart,
    EndFileEof,
    EndFileError,
    Other,
}

fn classify_event(event: &PlayerEvent) -> EventKind {
    match event {
        PlayerEvent::FileLoaded => EventKind::FileLoaded,
        PlayerEvent::PlaybackRestart => EventKind::PlaybackRestart,
        PlayerEvent::EndFile { reason, .. } => match reason {
            EndFileReason::Eof => EventKind::EndFileEof,
            EndFileReason::Error | EndFileReason::Unknown => EventKind::EndFileError,
            _ => EventKind::Other,
        },
        _ => EventKind::Other,
    }
}

#[cfg(test)]
impl Inner {
    fn run_scan_hook(&self) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .scan
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
    fn run_add_sub_hook(&self) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .add_sub
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
    fn run_add_subtitle_check_hook(&self) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .add_subtitle_check
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
    fn run_open_after_subscribe_hook(&self) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .open_after_subscribe
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
    fn run_health_before_sample_hook(&self) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .health_before_sample
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
    fn run_health_before_connection_hook(&self) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .health_before_connection
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
    fn run_open_before_probe_hook(&self) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .open_before_probe
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
}

impl Inner {
    fn load_generation(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .load_generation
    }

    /// Publishes a connection change unless the load it came from was replaced.
    fn set_connection_for_load(&self, generation: u64, open_id: u64, connection: ConnectionState) {
        self.controller
            .set_connection_if(open_id, connection, || self.load_generation() == generation);
    }

    fn sample_progress(
        &self,
        expected_generation: Option<u64>,
        skip_if_seeking: bool,
    ) -> Option<u64> {
        let (generation, open_id, file_id) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.closed || !state.loaded || state.current.is_none() {
                return None;
            }
            if let Some(expected) = expected_generation {
                if state.load_generation != expected {
                    return None;
                }
            }
            let file_id = state.file_id?;
            (state.load_generation, state.open_id, file_id)
        };
        let snapshot = self.controller.snapshot().ok()?;
        if snapshot.open_id != open_id {
            return None;
        }
        if skip_if_seeking && snapshot.seeking {
            return None;
        }
        if matches!(
            snapshot.status,
            PlaybackStatus::Idle | PlaybackStatus::Loading
        ) {
            return None;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed
            || !state.loaded
            || state.current.is_none()
            || state.load_generation != generation
            || state.file_id != Some(file_id)
        {
            return None;
        }
        if state.completed_written {
            if matches!(
                snapshot.status,
                PlaybackStatus::Playing | PlaybackStatus::Paused | PlaybackStatus::Buffering
            ) {
                state.completed_written = false;
            } else {
                return None;
            }
        }
        let completed = snapshot.status == PlaybackStatus::Ended;
        let sample = ProgressSample {
            file_id,
            position_ms: snapshot.position_ms,
            duration_ms: snapshot.duration_ms,
            completed,
        };
        if completed {
            state.completed_written = true;
        }
        Some(self.writer.submit(sample))
    }
}

fn prepare_companion_descriptors(inner: &Inner, video: &Path) -> Vec<SubtitleDescriptor> {
    #[cfg(test)]
    inner.run_scan_hook();
    let candidates = scan_companion_subtitles(video, inner.options.companion_limit);
    let video_stem = video
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let mut prepared = Vec::new();
    for candidate in candidates {
        match prepare_local_subtitle(
            &candidate.path,
            &inner.options.cache_dir,
            inner.options.cache_limit_bytes,
        ) {
            Ok(mpv_path) => {
                let subtitle_stem = candidate
                    .path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default()
                    .to_lowercase();
                let language = candidate.tags.language.clone();
                let same_name_without_language = language.is_none() && subtitle_stem == video_stem;
                let sort_name = candidate
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_lowercase();
                prepared.push(SubtitleDescriptor {
                    mpv_path,
                    title: candidate.tags.description,
                    lang: language.clone().unwrap_or_default(),
                    language,
                    forced: candidate.tags.forced,
                    default: candidate.tags.default,
                    same_name_without_language,
                    sort_name,
                    companion: true,
                });
            }
            Err(error) => tracing::warn!(
                path = %candidate.path.display(),
                %error,
                "skipping companion subtitle"
            ),
        }
    }
    prepared
}

fn plan_subtitle_selection(
    batch: &[PendingSubtitle],
    tracks: &[velox_player::MediaTrack],
    preferences: &[String],
    user_choice: bool,
) -> Vec<(PendingSubtitle, bool)> {
    let embedded = tracks.iter().find(|track| {
        track.track_type == TrackType::Subtitle
            && track.is_selected
            && !track.is_external
            && track.subtitle_role != Some(SubtitleRole::Secondary)
    });
    let embedded_rank = if preferences.is_empty() {
        None
    } else {
        language_rank(
            embedded.and_then(|track| track.lang.as_deref()),
            false,
            preferences,
        )
    };
    let mut best_index: Option<usize> = None;
    let mut best_key: Option<(usize, u8, u8, bool, String)> = None;
    if !user_choice {
        for (index, item) in batch.iter().enumerate() {
            if !matches!(item.select, SubtitleSelect::Auto) || item.descriptor.forced {
                continue;
            }
            let descriptor = &item.descriptor;
            let rank = if preferences.is_empty() {
                if descriptor.language.is_none() && descriptor.same_name_without_language {
                    Some((0usize, 2u8, 1u8))
                } else {
                    None
                }
            } else {
                language_rank(
                    descriptor.language.as_deref(),
                    descriptor.same_name_without_language,
                    preferences,
                )
            };
            let Some(rank) = rank else {
                continue;
            };
            let lang_key = (rank.0, rank.1, rank.2);
            if !preferences.is_empty() {
                if let Some(embedded_rank) = embedded_rank {
                    if lang_key > embedded_rank {
                        continue;
                    }
                }
            }
            let key = (
                lang_key.0,
                lang_key.1,
                lang_key.2,
                !descriptor.default,
                descriptor.sort_name.clone(),
            );
            if best_key
                .as_ref()
                .map(|current| key < *current)
                .unwrap_or(true)
            {
                best_key = Some(key);
                best_index = Some(index);
            }
        }
    }
    batch
        .iter()
        .enumerate()
        .map(|(index, item)| (item.clone(), Some(index) == best_index))
        .collect()
}

fn add_subtitle_batch(
    inner: &Arc<Inner>,
    generation: u64,
    batch: Vec<PendingSubtitle>,
    remember: bool,
) {
    if batch.is_empty() {
        return;
    }
    let planned = {
        let _op = inner
            .op_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        {
            let state = inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.closed || state.load_generation != generation || !state.loaded {
                return;
            }
        }
        let tracks = inner.controller.read_track_list().unwrap_or_default();
        let preferences = inner
            .config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .subtitle
            .preferred_languages
            .clone();
        let user_choice = inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .user_subtitle_choice;
        plan_subtitle_selection(&batch, &tracks, &preferences, user_choice)
    };
    for (item, planned_select) in planned {
        #[cfg(test)]
        inner.run_add_sub_hook();
        let _op = inner
            .op_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let select = {
            let state = inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.closed || state.load_generation != generation || !state.loaded {
                return;
            }
            match item.select {
                SubtitleSelect::Explicit(value) => value,
                SubtitleSelect::Auto => planned_select && !state.user_subtitle_choice,
            }
        };
        let path = item.descriptor.mpv_path.to_string_lossy();
        if let Err(error) = inner.controller.add_external_subtitle(
            &path,
            &item.descriptor.title,
            &item.descriptor.lang,
            select,
        ) {
            tracing::warn!(path = %path, %error, "failed to add subtitle");
            continue;
        }
        let mut state = inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed || state.load_generation != generation {
            continue;
        }
        let selected_path = item.descriptor.mpv_path.to_string_lossy().into_owned();
        let mut remembered_selection = false;
        if remember {
            state.external_subtitles.push(item.descriptor.clone());
            remembered_selection = true;
        }
        if select {
            if remembered_selection {
                state.selected_external_subtitle = Some(selected_path);
            }
            if matches!(item.select, SubtitleSelect::Explicit(true)) {
                state.user_subtitle_choice = true;
            }
            state.subtitle_track = Some(None);
        }
    }
}

fn restore_after_reload(
    inner: &Arc<Inner>,
    generation: u64,
    restore: ReloadRestore,
    remembered: Vec<SubtitleDescriptor>,
) {
    let batch: Vec<PendingSubtitle> = remembered
        .into_iter()
        .map(|descriptor| PendingSubtitle {
            generation,
            descriptor,
            select: SubtitleSelect::Explicit(false),
        })
        .collect();
    add_subtitle_batch(inner, generation, batch, false);
    let _op = inner
        .op_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    {
        let state = inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed || state.load_generation != generation || !state.loaded {
            return;
        }
    }
    if let Some(filename) = restore.selected_external_filename.clone() {
        let tracks = inner.controller.read_track_list().unwrap_or_default();
        let track = tracks.into_iter().find(|track| {
            track.track_type == TrackType::Subtitle
                && track.is_external
                && track.subtitle_role != Some(SubtitleRole::Secondary)
                && track.external_filename.as_deref().is_some_and(|found| {
                    found == filename || Path::new(found) == Path::new(&filename)
                })
        });
        if let Some(track) = track {
            let _ = inner.controller.select_subtitle_track(Some(track.id));
            let mut state = inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !state.closed && state.load_generation == generation {
                state.selected_external_subtitle = Some(filename);
                state.subtitle_track = Some(Some(track.id));
                state.user_subtitle_choice = false;
            }
        }
    } else if let Some(subtitle) = restore.subtitle_track_id {
        let _ = inner.controller.select_subtitle_track(subtitle);
    }
    if let Some(filename) = restore.selected_secondary_external_filename.clone() {
        let tracks = inner.controller.read_track_list().unwrap_or_default();
        let track = tracks.into_iter().find(|track| {
            track.track_type == TrackType::Subtitle
                && track.is_external
                && track.external_filename.as_deref().is_some_and(|found| {
                    found == filename || Path::new(found) == Path::new(&filename)
                })
        });
        if let Some(track) = track {
            let _ = inner.controller.select_secondary_subtitle(Some(track.id));
        }
    } else if let Some(secondary) = restore.secondary_track_id {
        let _ = inner.controller.select_secondary_subtitle(secondary);
    }
    let _ = inner.controller.set_audio_delay(restore.audio_delay_ms);
    let _ = inner
        .controller
        .set_subtitle_delay(restore.subtitle_delay_ms);
    let mut state = inner
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !state.closed && state.load_generation == generation {
        state.audio_delay_ms = Some(restore.audio_delay_ms);
        state.subtitle_delay_ms = Some(restore.subtitle_delay_ms);
    }
}

fn subtitle_worker(
    weak: Weak<Inner>,
    generation: u64,
    video: Option<PathBuf>,
    mut restore: Option<(ReloadRestore, Vec<SubtitleDescriptor>)>,
) {
    let Some(inner) = weak.upgrade() else {
        return;
    };
    if let Some(video) = video {
        let descriptors = prepare_companion_descriptors(&inner, &video);
        if !descriptors.is_empty() {
            let mut state = inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.closed || state.load_generation != generation {
                return;
            }
            for descriptor in descriptors {
                state.pending_subtitles.push(PendingSubtitle {
                    generation,
                    descriptor,
                    select: SubtitleSelect::Auto,
                });
            }
            inner.state_cv.notify_all();
        }
    }
    loop {
        let batch = {
            let mut state = inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if state.closed || state.load_generation != generation {
                    if state.subtitle_worker_generation == Some(generation) {
                        state.subtitle_worker_generation = None;
                    }
                    return;
                }
                if state.loaded {
                    let mut batch = Vec::new();
                    let mut rest = Vec::new();
                    for item in state.pending_subtitles.drain(..) {
                        if item.generation == generation {
                            batch.push(item);
                        } else {
                            rest.push(item);
                        }
                    }
                    state.pending_subtitles = rest;
                    if !batch.is_empty() {
                        break batch;
                    }
                    if restore.is_some() {
                        break Vec::new();
                    }
                    if state.subtitle_worker_generation == Some(generation) {
                        state.subtitle_worker_generation = None;
                    }
                    return;
                }
                state = inner
                    .state_cv
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        if !batch.is_empty() {
            add_subtitle_batch(&inner, generation, batch, true);
            continue;
        }
        if let Some((restore_state, remembered)) = restore.take() {
            restore_after_reload(&inner, generation, restore_state, remembered);
            continue;
        }
    }
}

impl Drop for PlayerSession {
    fn drop(&mut self) {
        self.shutdown_in_drop();
    }
}

fn apply_health_update(weak: &Weak<Inner>, token: &str, generation: u64, health: SourceHealth) {
    let Some(inner) = weak.upgrade() else {
        return;
    };
    let connection = match &health {
        SourceHealth::Healthy => ConnectionState::Ok,
        SourceHealth::Reconnecting { attempts, .. } => ConnectionState::Reconnecting {
            attempts: *attempts,
            buffered_left_ms: buffered_left_ms(
                &inner
                    .controller
                    .state()
                    .unwrap_or_else(|_| PlayerState::default()),
            ),
        },
        SourceHealth::Failed { category, message } => ConnectionState::Lost {
            category: map_category(*category),
            message: message.clone(),
        },
    };
    let open_id = {
        let mut state = inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed
            || state.token.as_deref() != Some(token)
            || state.load_generation != generation
        {
            return;
        }
        state.health = health.clone();
        state.open_id
    };
    #[cfg(test)]
    inner.run_health_before_connection_hook();
    inner.set_connection_for_load(generation, open_id, connection);
    if matches!(health, SourceHealth::Failed { .. }) {
        // Persist the current position when the connection is lost.
        #[cfg(test)]
        inner.run_health_before_sample_hook();
        let _ = inner.sample_progress(Some(generation), true);
    }
}

fn buffered_left_ms(state: &PlayerState) -> Option<u64> {
    let buffered = state.buffered_ms?;
    Some(buffered.saturating_sub(state.position_ms))
}

fn near_end(state: &PlayerState) -> bool {
    let Some(duration) = state.duration_ms else {
        return false;
    };
    let threshold = 5_000u64.max(duration.saturating_mul(2) / 100);
    let position = state.position_ms.min(duration);
    duration.saturating_sub(position) <= threshold
}

fn map_category(category: ErrorCategory) -> ConnectionLostKind {
    match category {
        ErrorCategory::Io => ConnectionLostKind::Io,
        ErrorCategory::Unauthorized => ConnectionLostKind::Unauthorized,
        ErrorCategory::PermissionDenied => ConnectionLostKind::PermissionDenied,
        ErrorCategory::NotFound => ConnectionLostKind::NotFound,
        ErrorCategory::Unreachable => ConnectionLostKind::Unreachable,
        ErrorCategory::Timeout => ConnectionLostKind::Timeout,
        ErrorCategory::Interrupted => ConnectionLostKind::Interrupted,
        ErrorCategory::SourceChanged => ConnectionLostKind::SourceChanged,
        ErrorCategory::Unsupported => ConnectionLostKind::Unsupported,
        ErrorCategory::InvalidResponse => ConnectionLostKind::InvalidResponse,
        ErrorCategory::InvalidRange => ConnectionLostKind::InvalidRange,
        ErrorCategory::Transient => ConnectionLostKind::Transient,
        ErrorCategory::CertificateUntrusted => ConnectionLostKind::CertificateUntrusted,
        ErrorCategory::TooLarge => ConnectionLostKind::TooLarge,
    }
}

fn subtitle_read_limit(ext: &str) -> u64 {
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    if matches!(lower.as_str(), "sup" | "idx") {
        128 * 1024 * 1024
    } else {
        MAX_TEXT_SUBTITLE_BYTES
    }
}

async fn read_source_all(
    source: Arc<dyn MediaSource>,
    limit: u64,
) -> Result<Vec<u8>, SessionError> {
    let total = source.content_length();
    if total > limit {
        return Err(SessionError::SubtitleTooLarge { limit });
    }
    let mut bytes = Vec::with_capacity(total as usize);
    let mut offset = 0u64;
    while offset < total {
        let want = ((total - offset) as usize).min(256 * 1024);
        let chunk = source.read_at(offset, want).await?;
        if chunk.is_empty() {
            break;
        }
        offset = offset.saturating_add(chunk.len() as u64);
        if bytes.len() as u64 + chunk.len() as u64 > limit {
            return Err(SessionError::SubtitleTooLarge { limit });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
