//! Public session interface: construction, opening, queue operations, events.

use super::{Handle, Inner};
use crate::core::bridge::FENCE_PROPERTY;
use crate::core::props::Prop;
use crate::core::types::{Command, CoreItem, OpenSpec, OpenTarget, PlayerSignal, RequestError};
use crate::queue::{QueueContents, QueueItem, QueueStart};
use crate::session::{
    MediaLocation, MediaResolver, OpenRequest, PlayerSession, ResolvedMedia, SessionError, StartAt,
};
use crate::shell::player::CACHE_PROPERTY;
use crate::subtitles::SkippedCompanionSubtitle;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use velox_player::{
    AfterPlayback, MpvBridge, PlayerConfig, PlayerError, PlayerEvent, PlayerListener, PlayerState,
    PropertyValue, QueueMode,
};
use velox_preview::PreviewIdentity;
use velox_protocol::source::BoxFuture;
use velox_protocol::HttpClient;
use velox_protocol::MediaSource;

struct LocalPathResolver {
    path: PathBuf,
    filename: String,
}

impl MediaResolver for LocalPathResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let path = self.path.clone();
        let filename = self.filename.clone();
        Box::pin(async move { Ok(ResolvedMedia::new(MediaLocation::LocalPath(path), filename)) })
    }
}

struct SourceResolver {
    source: Arc<dyn MediaSource>,
    filename: String,
}

impl MediaResolver for SourceResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let source = Arc::clone(&self.source);
        let filename = self.filename.clone();
        Box::pin(async move {
            let location = MediaLocation::Source {
                source,
                filename: filename.clone(),
            };
            Ok(ResolvedMedia::new(location, filename))
        })
    }
}

struct UrlResolver {
    client: Arc<HttpClient>,
    url: String,
    filename: String,
}

impl MediaResolver for UrlResolver {
    fn resolve_beside<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            let resolved = self.resolve(cancel).await?;
            Ok(resolved.with_preview_identity(PreviewIdentity {
                source: "url".into(),
                path: self.url.clone(),
                // The session puts the size of the opened source here.
                size: 0,
                modified: None,
            }))
        })
    }

    fn resolve<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let client = Arc::clone(&self.client);
        let url = self.url.clone();
        let filename = self.filename.clone();
        Box::pin(async move {
            let open = async move {
                let source = client
                    .open_media_source(&url)
                    .await
                    .map_err(SessionError::Protocol)?;
                let location = MediaLocation::Source {
                    source: Arc::new(source),
                    filename: filename.clone(),
                };
                Ok(ResolvedMedia::new(location, filename))
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                result = open => result,
            }
        })
    }
}

#[cfg(unix)]
struct FdResolver {
    fd: Mutex<Option<std::os::unix::io::OwnedFd>>,
}

#[cfg(unix)]
impl MediaResolver for FdResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let owned = self
            .fd
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        Box::pin(async move {
            let owned = owned
                .ok_or_else(|| SessionError::InvalidState("descriptor already used".into()))?;
            Ok(ResolvedMedia::new(
                MediaLocation::Fd {
                    fd: owned,
                    filename: None,
                },
                "media",
            ))
        })
    }
}

impl PlayerSession {
    /// Creates a session with default options.
    pub fn new(
        bridge: Arc<dyn MpvBridge>,
        config: PlayerConfig,
        listener: Arc<dyn PlayerListener>,
        cache_dir: PathBuf,
    ) -> Result<Arc<Self>, SessionError> {
        let options = crate::session::SessionOptions::new(config, cache_dir);
        Self::with_options(bridge, listener, options)
    }

    /// Creates a session with explicit options.
    pub fn with_options(
        bridge: Arc<dyn MpvBridge>,
        listener: Arc<dyn PlayerListener>,
        options: crate::session::SessionOptions,
    ) -> Result<Arc<Self>, SessionError> {
        Self::init(bridge, listener, options)
    }

    #[cfg(test)]
    pub(crate) fn test_settle(&self) {
        self.inner.settle();
    }

    #[cfg(test)]
    pub(crate) fn test_wait_player_quiet(&self) {
        self.inner.wait_player_quiet();
    }

    /// The library record of what is open, if it has one. Non-blocking.
    pub fn current_file_id(&self) -> Option<u64> {
        self.inner.current_file_id()
    }

    /// Returns the current state snapshot. Non-blocking.
    pub fn state(&self) -> PlayerState {
        self.inner.state()
    }

    /// Updates player configuration; options the player refuses are retried
    /// with the next update.
    pub fn update_config(&self, config: PlayerConfig) -> Result<(), SessionError> {
        self.inner
            .send_command(Command::UpdateConfig(Box::new(config)))
    }

    /// Reads an arbitrary mpv property directly from the bridge.
    pub fn get_property_string(&self, name: &str) -> Result<Option<String>, SessionError> {
        if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SessionError::Closed);
        }
        let Some(bridge) = self.inner.bridge() else {
            return Err(SessionError::Closed);
        };
        bridge
            .get_property_string(name)
            .map_err(|error| SessionError::Player(PlayerError::Bridge(error)))
    }

    fn check_open(&self) -> Result<(), SessionError> {
        if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SessionError::Closed);
        }
        Ok(())
    }

    /// Saves the current progress and waits at most the flush timeout.
    pub fn flush(&self) -> Result<(), SessionError> {
        self.check_open()?;
        let request = self.inner.next_request_id();
        let rx = self.inner.register_waiter(request);
        if let Err(error) = self.inner.send_command(Command::Flush(request)) {
            self.inner.cancel_waiter(request);
            return Err(error);
        }
        match rx.recv_timeout(self.inner.options.flush_timeout) {
            Ok(result) => Inner::reply_error(result),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                self.inner.cancel_waiter(request);
                Ok(())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(SessionError::Cancelled),
        }
    }

    /// Saves progress when entering background without waiting for the writer.
    pub fn on_background(&self) -> Result<(), SessionError> {
        self.inner.background_preview();
        self.inner.send_command(Command::Background)
    }

    /// Stops playback, clears the queue, and saves progress. Non-blocking.
    pub fn stop(&self) -> Result<(), SessionError> {
        self.inner.send_command(Command::Stop)
    }

    /// Closes the session. Idempotent.
    pub fn close(&self) -> Result<(), SessionError> {
        self.inner.shutdown()
    }

    /// Retries the current source or item.
    pub fn retry(&self) -> Result<(), SessionError> {
        self.inner.send_command(Command::Retry)
    }

    /// Notifies the session that the app returned to the foreground.
    pub fn on_foreground(&self) -> Result<(), SessionError> {
        self.inner.foreground_preview();
        self.inner.send_command(Command::Foreground)
    }

    /// What has been asked of the sources being read through the proxy.
    /// Read-only, apart from `slowest_ms` starting over.
    pub fn read_stats(&self) -> velox_protocol::ReadStats {
        let proxy = self
            .inner
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        proxy.map(|proxy| proxy.read_stats()).unwrap_or_default()
    }

    /// How long playback last waited for data, in milliseconds.
    pub fn last_wait_ms(&self) -> u64 {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.core.last_wait_ms()
    }

    /// Notifies the session that the network changed. Non-blocking.
    pub fn on_network_changed(&self) {
        let _ = self.inner.send_command(Command::NetworkChanged);
    }

    /// Opens an absolute local path directly in mpv without the proxy.
    ///
    /// Like every `open` function it returns the new
    /// [`PlayerState::open_id`].
    pub fn open_local(
        &self,
        path: impl Into<PathBuf>,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        let path = path.into();
        if !path.is_absolute() {
            return Err(SessionError::InvalidArgument {
                field: "path",
                reason: "local path must be absolute".into(),
            });
        }
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("media")
            .to_string();
        let resolver: Handle = Arc::new(LocalPathResolver {
            path: path.clone(),
            filename,
        });
        self.open_with_resolver_inner(resolver, OpenTarget::LocalPath(path), request)
    }

    /// Opens a media source through the shared proxy.
    pub fn open_source(
        &self,
        source: Arc<dyn MediaSource>,
        filename: impl Into<String>,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        let filename = filename.into();
        let resolver: Handle = Arc::new(SourceResolver {
            source,
            filename: filename.clone(),
        });
        self.open_with_resolver_inner(resolver, OpenTarget::Resolver, request)
    }

    /// Opens an HTTP(S) URL through the shared proxy.
    pub fn open_url(&self, url: &str, request: OpenRequest) -> Result<u64, SessionError> {
        let parsed = HttpClient::parse_url(url).map_err(SessionError::Protocol)?;
        let filename = parsed
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .filter(|name| !name.is_empty())
            .unwrap_or("media")
            .to_string();
        self.inner.run_open_before_probe_hook();
        if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SessionError::Cancelled);
        }
        let client = self.inner.http_client().map_err(|error| match error {
            SessionError::Protocol(error) => SessionError::Protocol(error),
            other => other,
        })?;
        let resolver: Handle = Arc::new(UrlResolver {
            client,
            url: url.to_string(),
            filename,
        });
        self.open_with_resolver_inner(resolver, OpenTarget::Url(url.to_string()), request)
    }

    /// Opens an owned file descriptor on Unix.
    pub fn open_fd(&self, fd: i32, request: OpenRequest) -> Result<u64, SessionError> {
        #[cfg(unix)]
        {
            let owned = super::descriptors::adopt(fd)?;
            let duplicate = owned
                .try_clone()
                .map_err(|error| SessionError::InvalidArgument {
                    field: "fd",
                    reason: format!("cannot duplicate descriptor: {error}"),
                })?;
            let meta = std::fs::File::from(duplicate).metadata().map_err(|error| {
                SessionError::InvalidArgument {
                    field: "fd",
                    reason: format!("cannot stat descriptor: {error}"),
                }
            })?;
            if !meta.file_type().is_file() {
                return Err(SessionError::InvalidArgument {
                    field: "fd",
                    reason: "descriptor is not a regular file".into(),
                });
            }
            self.check_open()?;
            let resolver: Handle = Arc::new(FdResolver {
                fd: Mutex::new(Some(owned)),
            });
            self.open_with_resolver_inner(
                resolver,
                OpenTarget::Descriptor { regular_file: true },
                request,
            )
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
    pub fn open(&self, location: MediaLocation, request: OpenRequest) -> Result<u64, SessionError> {
        match location {
            MediaLocation::LocalPath(path) => self.open_local(path, request),
            MediaLocation::Fd { fd, .. } => {
                #[cfg(unix)]
                {
                    use std::os::unix::io::IntoRawFd;
                    self.open_fd(fd.into_raw_fd(), request)
                }
                #[cfg(not(unix))]
                {
                    self.open_fd(fd, request)
                }
            }
            MediaLocation::Source { source, filename } => {
                self.open_source(source, filename, request)
            }
        }
    }

    /// Opens media through a [`MediaResolver`]. Asynchronous.
    pub fn open_with_resolver(
        &self,
        resolver: Arc<dyn MediaResolver>,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        self.open_with_resolver_inner(
            Arc::clone(&resolver) as Handle,
            OpenTarget::Resolver,
            request,
        )
    }

    /// Starts [`Self::open_with_resolver`] in the background. Same behavior
    /// as the synchronous-looking variant, which is also asynchronous.
    pub fn open_with_resolver_async(
        &self,
        resolver: Arc<dyn MediaResolver>,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        self.open_with_resolver(resolver, request)
    }

    fn open_with_resolver_inner(
        &self,
        resolver: Handle,
        target: OpenTarget,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        let spec = OpenSpec {
            source: resolver,
            target,
            title: request.title,
            file_id: request.file_id,
            start_at: request.start_at,
            paused: request.paused,
        };
        self.inner.send_open(Command::Open(spec))
    }

    pub(super) fn core_items(items: Vec<QueueItem>) -> Vec<CoreItem<Handle>> {
        items
            .into_iter()
            .map(|item| CoreItem {
                key: item.key,
                title: item.title,
                file_id: item.file_id,
                plays_on_its_own: item.resolver.plays_on_its_own(),
                source: item.resolver as Handle,
            })
            .collect()
    }

    /// Opens a queue starting at `start`.
    pub fn open_queue(
        &self,
        items: Vec<QueueItem>,
        start: impl Into<QueueStart>,
        start_at: StartAt,
        paused: bool,
    ) -> Result<u64, SessionError> {
        let items = Self::core_items(items);
        let start = start.into();
        self.inner.send_open(Command::OpenQueue {
            items,
            start,
            start_at,
            paused,
        })
    }

    /// Advances to the next queue item.
    pub fn next(&self) -> Result<(), SessionError> {
        self.inner.send_command(Command::Next)
    }

    /// Goes back one item. In shuffle mode that is the item played before the
    /// current one; in the other modes it is the item listed before it.
    pub fn previous(&self) -> Result<(), SessionError> {
        self.inner.send_command(Command::Previous)
    }

    /// Jumps to a queue item by key.
    pub fn jump(&self, key: impl AsRef<str>) -> Result<(), SessionError> {
        self.inner
            .send_command(Command::Jump(key.as_ref().to_string()))
    }

    /// Replaces queue items; playback continues if the current key remains.
    pub fn replace_queue(&self, items: Vec<QueueItem>) -> Result<(), SessionError> {
        self.inner
            .send_command(Command::ReplaceQueue(Self::core_items(items)))
    }

    /// Moves the item identified by `key` to `new_position`.
    pub fn move_item(&self, key: impl AsRef<str>, new_position: usize) -> Result<(), SessionError> {
        self.inner.send_command(Command::MoveItem {
            key: key.as_ref().to_string(),
            to: new_position,
        })
    }

    /// Drops an item from the queue. The current one keeps playing.
    pub fn remove_item(&self, key: impl AsRef<str>) -> Result<(), SessionError> {
        self.inner
            .send_command(Command::RemoveItem(key.as_ref().to_string()))
    }

    /// Replaces the items of the queue opened as `open_id`, for a list that
    /// was still being put together when it was opened. Does nothing once
    /// something else was opened or playback stopped, and cancels no pending
    /// open.
    pub fn replace_queue_for(
        &self,
        open_id: u64,
        items: Vec<QueueItem>,
    ) -> Result<(), SessionError> {
        self.inner.send_command(Command::ReplaceQueueFor {
            open_id,
            items: Self::core_items(items),
        })
    }

    /// The listed items in order. Non-blocking.
    pub fn queue_contents(&self) -> QueueContents {
        self.inner.queue_contents()
    }

    /// Sets the queue playback mode.
    pub fn set_queue_mode(&self, mode: QueueMode) -> Result<(), SessionError> {
        self.inner.send_command(Command::SetQueueMode(mode))
    }

    /// Returns the current queue mode.
    pub fn queue_mode(&self) -> QueueMode {
        self.inner.queue_mode()
    }

    /// Sets what happens when the current item finishes.
    pub fn set_after_playback(&self, after: AfterPlayback) -> Result<(), SessionError> {
        self.inner.send_command(Command::SetAfterPlayback(after))
    }

    /// Alias for [`Self::set_after_playback`].
    pub fn set_queue_after_playback(&self, after: AfterPlayback) -> Result<(), SessionError> {
        self.set_after_playback(after)
    }

    /// Sets the deterministic shuffle seed.
    pub fn set_shuffle_seed(&self, seed: u64) {
        let _ = self.inner.send_command(Command::SetShuffleSeed(seed));
    }

    /// Alias for [`Self::set_shuffle_seed`].
    pub fn set_random_seed(&self, seed: u64) {
        self.set_shuffle_seed(seed);
    }

    /// Forwards an mpv property change from the event thread.
    pub fn on_property_changed(
        &self,
        name: &str,
        value: PropertyValue,
    ) -> Result<(), SessionError> {
        if name == FENCE_PROPERTY {
            let number = match value {
                PropertyValue::Int64(number) if number >= 0 => Some(number as u64),
                PropertyValue::Text(text) => text.trim_matches('"').parse::<u64>().ok(),
                _ => None,
            };
            if let Some(number) = number {
                self.inner
                    .feed_input(crate::core::types::Input::Player(PlayerSignal::Fence(
                        number,
                    )));
            }
            return Ok(());
        }
        let prop = match (name, value) {
            (CACHE_PROPERTY, PropertyValue::Text(text)) => self.inner.cache_sample(&text),
            (name, value) => Prop::parse(name, value),
        };
        if let Some(prop) = prop {
            self.inner
                .feed_input(crate::core::types::Input::Player(PlayerSignal::Prop(prop)));
        }
        Ok(())
    }

    /// Forwards an mpv event from the event thread.
    pub fn on_event(&self, event: PlayerEvent) -> Result<(), SessionError> {
        if matches!(event, PlayerEvent::PlaybackRestart) {
            self.inner.seal_shaders_soon();
        }
        self.inner
            .feed_input(crate::core::types::Input::Player(PlayerSignal::Event(
                event,
            )));
        Ok(())
    }

    /// Companion subtitles skipped by the automatic download limits.
    pub fn skipped_companion_subtitles(&self) -> Vec<SkippedCompanionSubtitle> {
        self.inner.skipped_subtitles()
    }

    /// The same, with the progress of those being downloaded on request.
    pub fn companion_subtitle_offers(&self) -> Vec<crate::session::SubtitleOffer> {
        self.inner.subtitle_offers()
    }
}

impl Drop for PlayerSession {
    fn drop(&mut self) {
        if !self.public {
            return;
        }
        if self
            .inner
            .public_handles
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst)
            == 1
        {
            let inner = Arc::clone(&self.inner);
            let _ = std::thread::Builder::new()
                .name("velox-session-drop".into())
                .spawn(move || {
                    let _ = inner.shutdown();
                });
        }
    }
}

// Keep the request helper accessible to controls/subtitles.
impl Inner {
    pub(crate) fn wait_for_reply(
        &self,
        request: crate::core::types::RequestId,
        rx: std::sync::mpsc::Receiver<Result<(), RequestError>>,
    ) -> Result<(), SessionError> {
        match rx.recv() {
            Ok(result) => Inner::reply_error(result),
            Err(_) => {
                self.cancel_waiter(request);
                Err(SessionError::Cancelled)
            }
        }
    }

    pub(crate) fn run_subtitle_command(
        &self,
        build: impl FnOnce(crate::core::types::RequestId) -> Command<Handle>,
    ) -> Result<(), SessionError> {
        let request = self.next_request_id();
        let rx = self.register_waiter(request);
        if let Err(error) = self.send_command(build(request)) {
            self.cancel_waiter(request);
            return Err(error);
        }
        self.wait_for_reply(request, rx)
    }
}
