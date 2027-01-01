//! Fetches artwork when a page asks for it and keeps it in a bounded cache.
//!
//! An image comes from the metadata service or from a file in a source. Either
//! way it ends up as a file the app can open. Requests for the same file share
//! one fetch, at most four fetches run at once, and a fetch nobody waits for any
//! more is dropped.

mod gate;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;
use velox_metadata::{image_url_for_width, ImageError, ImageStore, StoredImage, MAX_IMAGE_BYTES};
use velox_model::library::{ImageKind, ImageRecord, MediaRef, SidecarFile};
use velox_protocol::source::BoxFuture;
use velox_storage::{CacheTarget, CachedFile, VeloxDatabase};

use gate::Gate;

use crate::playing::{Playing, PlayingSource};

/// The default size limit of the cache.
pub const DEFAULT_CACHE_BYTES: u64 = 500 * 1024 * 1024;
/// A last-used time is written at most this often per image.
const TOUCH_EVERY_SECS: i64 = 60 * 60;
/// How long last-used times gather before they are written together.
const TOUCH_DELAY: Duration = Duration::from_secs(5);

/// Why a source file could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceReadError {
    /// The source cannot be reached right now.
    Offline,
    /// The file is gone.
    NotFound,
    /// The file is bigger than asked for.
    TooLarge,
    Other,
}

/// Reads image files out of sources.
pub trait ImageSources: Send + Sync + 'static {
    /// Reads a whole file of at most `max_bytes`. Dropping the future stops
    /// the read.
    fn read<'a>(
        &'a self,
        source_id: u64,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SourceReadError>>;
}

/// Where the cache lives and how it behaves.
#[derive(Debug, Clone)]
pub struct ImageLoaderConfig {
    /// A directory the cache has to itself.
    pub directory: PathBuf,
    pub max_bytes: u64,
    /// The address image sizes can be chosen under.
    pub tmdb_image_base: String,
    pub connect_timeout: Duration,
    /// Limit for one whole download or source read.
    pub fetch_timeout: Duration,
    /// Eviction leaves a file handed out this recently.
    pub keep_recent: Duration,
    /// How long after starting unused files are cleaned up.
    pub cleanup_delay: Duration,
}

impl ImageLoaderConfig {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            max_bytes: DEFAULT_CACHE_BYTES,
            tmdb_image_base: velox_metadata::TmdbConfig::default().image_base,
            connect_timeout: Duration::from_secs(10),
            fetch_timeout: Duration::from_secs(60),
            keep_recent: Duration::from_secs(60),
            cleanup_delay: Duration::from_secs(10),
        }
    }
}

/// A file ready to be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedImage {
    /// Absolute path.
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ImageLoadError {
    /// There is no such image.
    #[error("no image")]
    NotAvailable,
    /// The server or source could not be reached; trying later may work.
    #[error("image cannot be reached")]
    Unreachable,
    /// The data is damaged, too large or in an unsupported format.
    #[error("image is broken or too large")]
    Broken,
    #[error("cancelled")]
    Cancelled,
    #[error("closed")]
    Closed,
    /// The cache or the database could not be read or written.
    #[error("image cache storage failed")]
    Storage,
}

impl From<ImageError> for ImageLoadError {
    fn from(error: ImageError) -> Self {
        match error {
            ImageError::NotFound | ImageError::InvalidUrl | ImageError::InvalidPath => {
                Self::NotAvailable
            }
            ImageError::Offline | ImageError::HttpStatus(_) => Self::Unreachable,
            ImageError::TooLarge
            | ImageError::TooManyPixels
            | ImageError::UnsupportedFormat
            | ImageError::InvalidImage => Self::Broken,
            ImageError::Io(_) => Self::Storage,
        }
    }
}

type Outcome = Result<LoadedImage, ImageLoadError>;

/// One file to fetch.
enum Fetch {
    Download {
        url: String,
        covers_width: u32,
        remote_url: String,
    },
    Read(SidecarFile),
}

impl Fetch {
    fn key(&self) -> String {
        match self {
            Fetch::Download { url, .. } => url.clone(),
            Fetch::Read(file) => file_key(file),
        }
    }
}

fn file_key(file: &SidecarFile) -> String {
    format!(
        "file:{}:{}:{:?}:{:?}:{}",
        file.source_id, file.size_bytes, file.modified_at_epoch_sec, file.etag, file.path
    )
}

fn source_key(source_id: u64) -> String {
    format!("source:{source_id}")
}

/// What one candidate offers without fetching anything.
enum Cached {
    /// Its file is good for this request.
    Ready(LoadedImage),
    /// It has a file, but a narrower one than asked for.
    Narrow(LoadedImage),
    Missing,
}

struct Job {
    serial: u64,
    waiters: usize,
    abort: AbortHandle,
    outcome: watch::Receiver<Option<Outcome>>,
}

#[derive(Default)]
struct State {
    jobs: HashMap<String, Job>,
    next_serial: u64,
    /// Files handed out lately, which eviction leaves alone.
    recent: HashMap<String, Instant>,
    /// Last-used times not yet written.
    touched: HashMap<u64, i64>,
    flush_scheduled: bool,
}

/// Guards the cache directory: whoever adds or deletes files holds this.
#[derive(Default)]
struct Files {
    /// Size of the cache, once measured.
    bytes: Option<u64>,
}

struct Inner {
    db: Arc<VeloxDatabase>,
    sources: Arc<dyn ImageSources>,
    store: ImageStore,
    config: ImageLoaderConfig,
    handle: Handle,
    gate: Arc<Gate>,
    playing: Arc<Playing>,
    state: Mutex<State>,
    files: Mutex<Files>,
    /// Bumped by `clear`, so fetches started before it store nothing.
    generation: AtomicU64,
    closed: AtomicBool,
    shutdown: CancellationToken,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_epoch_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// The artwork cache of one library.
///
/// All methods are safe to call from any thread.
#[derive(Clone)]
pub struct ImageLoader {
    inner: Arc<Inner>,
}

impl ImageLoader {
    /// Fetches run on `handle`. Unused files are cleaned up once, a while
    /// after starting.
    pub fn new(
        db: Arc<VeloxDatabase>,
        sources: Arc<dyn ImageSources>,
        config: ImageLoaderConfig,
        handle: Handle,
    ) -> Self {
        let playing = Arc::new(Playing::default());
        let store = ImageStore::with_timeouts(
            &config.directory,
            config.connect_timeout,
            config.fetch_timeout,
        );
        let inner = Arc::new(Inner {
            db,
            sources,
            store,
            handle,
            gate: Gate::new(Arc::clone(&playing)),
            playing,
            state: Mutex::new(State::default()),
            files: Mutex::new(Files::default()),
            generation: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            shutdown: CancellationToken::new(),
            config,
        });
        inner.handle.spawn(clean_up_later(
            Arc::downgrade(&inner),
            inner.shutdown.clone(),
        ));
        Self { inner }
    }

    /// The file showing image `image_id` at least `min_width` pixels wide,
    /// fetching it if needed. A cached file is returned without touching the
    /// network or a source. When the image cannot be had, the next one of the
    /// same item and kind is used instead.
    ///
    /// Returns `Cancelled` as soon as `cancel` fires. Dropping the future has
    /// the same effect on the fetch. Needs no particular runtime.
    pub async fn load(
        &self,
        image_id: u64,
        min_width: u32,
        cancel: &CancellationToken,
    ) -> Result<LoadedImage, ImageLoadError> {
        if self.is_closed() {
            return Err(ImageLoadError::Closed);
        }
        tokio::select! {
            biased;
            _ = self.inner.shutdown.cancelled() => Err(ImageLoadError::Closed),
            _ = cancel.cancelled() => Err(ImageLoadError::Cancelled),
            outcome = self.find_or_fetch(image_id, min_width) => outcome,
        }
    }

    /// Says that a file of the source is being played: until the returned
    /// mark is dropped, only one image at a time is read from that source.
    /// Never blocks.
    pub fn playing_source(&self, source_id: u64) -> PlayingSource {
        self.inner.playing.mark(source_id)
    }

    /// The record of what is playing, for other background readers.
    pub fn playing(&self) -> Arc<Playing> {
        Arc::clone(&self.inner.playing)
    }

    /// Forgets that servers and sources could not be reached.
    pub fn network_changed(&self) {
        self.inner.store.clear_offline_failures();
    }

    /// Bytes the cached images take on disk.
    pub async fn cache_size(&self) -> Result<u64, ImageLoadError> {
        self.blocking(|inner| {
            let kept = inner.user_paths()?;
            Ok(inner.store.disk_usage(&kept))
        })
        .await
    }

    /// Deletes every cached image. Requests in progress end with `Cancelled`.
    /// Images the user made stay.
    pub async fn clear(&self) -> Result<(), ImageLoadError> {
        if self.is_closed() {
            return Err(ImageLoadError::Closed);
        }
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        self.inner.abort_jobs();
        self.blocking(|inner| {
            let mut files = lock(&inner.files);
            inner
                .db
                .forget_all_cached_files()
                .map_err(|_| ImageLoadError::Storage)?;
            let kept = inner.user_paths()?;
            inner.delete_unlisted(kept)?;
            files.bytes = Some(0);
            inner.store.clear_failures();
            lock(&inner.state).recent.clear();
            Ok(())
        })
        .await
    }

    /// Deletes cached files that no image refers to any more, after rows were
    /// removed or replaced.
    pub async fn remove_unused(&self) -> Result<(), ImageLoadError> {
        self.blocking(|inner| {
            let mut files = lock(&inner.files);
            files.bytes = None;
            inner.delete_unlisted(inner.referenced_paths()?)
        })
        .await
    }

    /// Fetches artwork that no library item owns yet, such as the poster of
    /// a search result. It shares the cache and the limits of [`Self::load`].
    pub async fn load_remote(
        &self,
        remote_url: &str,
        min_width: u32,
        cancel: CancellationToken,
    ) -> Result<LoadedImage, ImageLoadError> {
        if self.is_closed() {
            return Err(ImageLoadError::Closed);
        }
        let record = ImageRecord {
            id: 0,
            owner: MediaRef::Movie(0),
            kind: ImageKind::Poster,
            remote_url: Some(remote_url.to_string()),
            local_path: None,
            width: None,
            height: None,
            size_bytes: 0,
            last_used_at_epoch_sec: 0,
            user_generated: false,
            created_at_epoch_sec: 0,
            sidecar: None,
            covers_width: None,
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ImageLoadError::Cancelled),
            _ = self.inner.shutdown.cancelled() => Err(ImageLoadError::Closed),
            outcome = self.fetch(&record, min_width) => outcome,
        }
    }

    /// Keeps a picture the user supplied. It stays only while an image row
    /// refers to it.
    pub async fn store_user_image(&self, bytes: Vec<u8>) -> Result<StoredImage, ImageLoadError> {
        self.blocking(move |inner| {
            let _files = lock(&inner.files);
            inner
                .store
                .store_bytes(&bytes)
                .map_err(|_| ImageLoadError::Broken)
        })
        .await
    }

    /// Writes the gathered last-used times. Blocking.
    pub fn flush(&self) {
        self.inner.flush();
    }

    /// Ends every request with `Closed` and drops their fetches. Returns at
    /// once.
    pub fn close(&self) {
        if self.inner.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inner.shutdown.cancel();
        self.inner.abort_jobs();
    }

    fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Inner) -> Result<T, ImageLoadError> + Send + 'static,
    ) -> Result<T, ImageLoadError> {
        let inner = Arc::clone(&self.inner);
        match self.inner.handle.spawn_blocking(move || work(&inner)).await {
            Ok(result) => result,
            Err(_) if self.is_closed() => Err(ImageLoadError::Closed),
            Err(_) => Err(ImageLoadError::Storage),
        }
    }

    async fn find_or_fetch(&self, image_id: u64, min_width: u32) -> Outcome {
        let (first, cached, others) = self
            .blocking(move |inner| {
                let mut candidates = inner
                    .db
                    .image_candidates(image_id)
                    .map_err(|_| ImageLoadError::Storage)?
                    .into_iter();
                let first = candidates.next().ok_or(ImageLoadError::NotAvailable)?;
                let cached = inner.cached(&first, min_width)?;
                Ok((first, cached, candidates.collect::<Vec<_>>()))
            })
            .await?;

        let narrow = match cached {
            Cached::Ready(image) => {
                self.inner.touch(&first);
                return Ok(image);
            }
            Cached::Narrow(image) => Some(image),
            Cached::Missing => None,
        };
        let mut failed = match self.fetch(&first, min_width).await {
            Ok(image) => return Ok(image),
            Err(error) => error,
        };
        if matches!(failed, ImageLoadError::Cancelled | ImageLoadError::Closed) {
            return Err(failed);
        }
        // A smaller copy of the right picture beats another picture.
        if let Some(image) = narrow {
            self.inner.touch(&first);
            return Ok(image);
        }
        // Once the image server is unreachable the other downloads would only
        // wait for the same timeout.
        let mut server_down = first.sidecar.is_none() && failed == ImageLoadError::Unreachable;
        for record in others {
            let candidate = record.clone();
            let cached = self
                .blocking(move |inner| inner.cached(&candidate, min_width))
                .await?;
            let outcome = match cached {
                Cached::Ready(image) => {
                    self.inner.touch(&record);
                    return Ok(image);
                }
                _ if server_down && record.sidecar.is_none() => continue,
                Cached::Narrow(image) => Ok(self.fetch(&record, min_width).await.unwrap_or(image)),
                Cached::Missing => self.fetch(&record, min_width).await,
            };
            match outcome {
                Ok(image) => return Ok(image),
                Err(error @ (ImageLoadError::Cancelled | ImageLoadError::Closed)) => {
                    return Err(error)
                }
                Err(error) => {
                    server_down |= record.sidecar.is_none() && error == ImageLoadError::Unreachable;
                    failed = worse(failed, error);
                }
            }
        }
        Err(failed)
    }

    /// Joins the fetch of `record`'s file, starting it if nobody has.
    async fn fetch(&self, record: &ImageRecord, min_width: u32) -> Outcome {
        let fetch = match (&record.sidecar, &record.remote_url) {
            (Some(file), _) => Fetch::Read(file.clone()),
            (None, Some(remote_url)) => {
                let (url, covers_width) = image_url_for_width(
                    &self.inner.config.tmdb_image_base,
                    record.kind,
                    remote_url,
                    min_width,
                );
                Fetch::Download {
                    url,
                    covers_width,
                    remote_url: remote_url.clone(),
                }
            }
            (None, None) => return Err(ImageLoadError::NotAvailable),
        };
        let key = fetch.key();
        let mut waiter = self.join(key, fetch)?;
        let outcome = match waiter.outcome.wait_for(Option::is_some).await {
            Ok(outcome) => outcome.clone(),
            // The fetch was dropped under us.
            Err(_) => None,
        };
        outcome.unwrap_or_else(|| {
            Err(if self.is_closed() {
                ImageLoadError::Closed
            } else {
                ImageLoadError::Cancelled
            })
        })
    }

    fn join(&self, key: String, fetch: Fetch) -> Result<Waiter, ImageLoadError> {
        let mut state = lock(&self.inner.state);
        // Checked under the lock that `close` aborts under.
        if self.is_closed() {
            return Err(ImageLoadError::Closed);
        }
        if let Some(job) = state.jobs.get_mut(&key) {
            job.waiters += 1;
            return Ok(Waiter {
                inner: Arc::clone(&self.inner),
                serial: job.serial,
                outcome: job.outcome.clone(),
                key,
            });
        }
        state.next_serial += 1;
        let serial = state.next_serial;
        let (sender, outcome) = watch::channel(None);
        let inner = Arc::clone(&self.inner);
        let generation = inner.generation.load(Ordering::SeqCst);
        let finished = key.clone();
        let task = self.inner.handle.spawn(async move {
            let result = inner.run(fetch, generation).await;
            let mut state = lock(&inner.state);
            if state
                .jobs
                .get(&finished)
                .is_some_and(|j| j.serial == serial)
            {
                state.jobs.remove(&finished);
            }
            drop(state);
            let _ = sender.send(Some(result));
        });
        state.jobs.insert(
            key.clone(),
            Job {
                serial,
                waiters: 1,
                abort: task.abort_handle(),
                outcome: outcome.clone(),
            },
        );
        Ok(Waiter {
            inner: Arc::clone(&self.inner),
            serial,
            outcome,
            key,
        })
    }
}

/// Of two failures, the one to report: something that may work later wins over
/// something that will not.
fn worse(a: ImageLoadError, b: ImageLoadError) -> ImageLoadError {
    let weight = |error| match error {
        ImageLoadError::Storage => 3,
        ImageLoadError::Unreachable => 2,
        ImageLoadError::Broken => 1,
        _ => 0,
    };
    if weight(b) > weight(a) {
        b
    } else {
        a
    }
}

/// One request's share in a fetch. The fetch is dropped with its last share.
struct Waiter {
    inner: Arc<Inner>,
    key: String,
    serial: u64,
    outcome: watch::Receiver<Option<Outcome>>,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let mut state = lock(&self.inner.state);
        let Some(job) = state.jobs.get_mut(&self.key) else {
            return;
        };
        if job.serial != self.serial {
            return;
        }
        job.waiters -= 1;
        if job.waiters == 0 {
            job.abort.abort();
            state.jobs.remove(&self.key);
        }
    }
}

impl Inner {
    fn abort_jobs(&self) {
        for (_, job) in lock(&self.state).jobs.drain() {
            job.abort.abort();
        }
    }

    fn user_paths(&self) -> Result<HashSet<String>, ImageLoadError> {
        self.db
            .user_image_paths()
            .map_err(|_| ImageLoadError::Storage)
    }

    fn loaded(&self, relative: &str, width: u32, height: u32) -> LoadedImage {
        lock(&self.state)
            .recent
            .insert(relative.to_string(), Instant::now());
        LoadedImage {
            path: self.store.root().join(relative),
            width,
            height,
        }
    }

    /// Blocking.
    fn cached(
        self: &Inner,
        record: &ImageRecord,
        min_width: u32,
    ) -> Result<Cached, ImageLoadError> {
        let Some(relative) = record.local_path.as_deref() else {
            return Ok(Cached::Missing);
        };
        let width = record.width.unwrap_or(0);
        let height = record.height.unwrap_or(0);
        // Listed as recent before the check, so eviction cannot slip between.
        let image = self.loaded(relative, width, height);
        let present =
            std::fs::metadata(&image.path).is_ok_and(|file| file.is_file() && file.len() > 0);
        if !present {
            // The system may empty cache directories.
            if !record.user_generated {
                self.db
                    .forget_cached_file(relative)
                    .map_err(|_| ImageLoadError::Storage)?;
                lock(&self.files).bytes = None;
            }
            return Ok(Cached::Missing);
        }
        let enough = record.user_generated
            || width >= min_width
            || match &record.remote_url {
                Some(url) if record.sidecar.is_none() => {
                    let (_, needed) = image_url_for_width(
                        &self.config.tmdb_image_base,
                        record.kind,
                        url,
                        min_width,
                    );
                    record.covers_width.unwrap_or(0) >= needed
                }
                _ => true,
            };
        Ok(if enough {
            Cached::Ready(image)
        } else {
            Cached::Narrow(image)
        })
    }

    /// Records that an image was used, to be written with others.
    fn touch(self: &Arc<Self>, record: &ImageRecord) {
        let now = now_epoch_sec();
        if now.saturating_sub(record.last_used_at_epoch_sec) < TOUCH_EVERY_SECS {
            return;
        }
        let mut state = lock(&self.state);
        state.touched.insert(record.id, now);
        if state.flush_scheduled {
            return;
        }
        state.flush_scheduled = true;
        drop(state);
        let weak = Arc::downgrade(self);
        self.handle.spawn(async move {
            tokio::time::sleep(TOUCH_DELAY).await;
            if let Some(inner) = weak.upgrade() {
                let _ = tokio::task::spawn_blocking(move || inner.flush()).await;
            }
        });
    }

    fn flush(&self) {
        let used: Vec<(u64, i64)> = {
            let mut state = lock(&self.state);
            state.flush_scheduled = false;
            state.touched.drain().collect()
        };
        if self.db.touch_images(&used).is_err() {
            tracing::warn!("could not record image use");
        }
    }

    async fn run(self: &Arc<Self>, fetch: Fetch, generation: u64) -> Outcome {
        match fetch {
            Fetch::Download {
                url,
                covers_width,
                remote_url,
            } => {
                self.download(url, covers_width, remote_url, generation)
                    .await
            }
            Fetch::Read(file) => self.read(file, generation).await,
        }
    }

    async fn on_blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Inner) -> Result<T, ImageLoadError> + Send + 'static,
    ) -> Result<T, ImageLoadError> {
        let inner = Arc::clone(self);
        self.handle
            .spawn_blocking(move || work(&inner))
            .await
            .map_err(|_| ImageLoadError::Storage)?
    }

    async fn download(
        self: &Arc<Self>,
        url: String,
        covers_width: u32,
        remote_url: String,
        generation: u64,
    ) -> Outcome {
        // Another row, or an earlier run, may have left the file already.
        let (address, remote) = (url.clone(), remote_url.clone());
        let existing = self
            .on_blocking(move |inner| {
                let _files = lock(&inner.files);
                match inner.store.stored_for_url(&address) {
                    Ok(Some(stored)) => inner
                        .record(
                            CacheTarget::Remote(&remote),
                            &stored,
                            covers_width,
                            generation,
                        )
                        .map(Some),
                    _ => Ok(None),
                }
            })
            .await?;
        if let Some(image) = existing {
            return Ok(image);
        }
        if let Some(error) = self.store.cached_failure(&url) {
            return Err(error.into());
        }
        let _slot = self.gate.acquire(None).await;
        if let Some(error) = self.store.cached_failure(&url) {
            return Err(error.into());
        }
        let bytes = match tokio::time::timeout(self.config.fetch_timeout, self.store.fetch(&url))
            .await
            .unwrap_or(Err(ImageError::Offline))
        {
            Ok(bytes) => bytes,
            Err(error) => {
                self.store.record_failure(&url, error.clone());
                return Err(error.into());
            }
        };
        self.on_blocking(move |inner| {
            let mut files = lock(&inner.files);
            inner.check_generation(generation)?;
            let stored = inner
                .store
                .store_downloaded(&url, &bytes)
                .inspect_err(|error| inner.store.record_failure(&url, error.clone()))?;
            let image = inner.record(
                CacheTarget::Remote(&remote_url),
                &stored,
                covers_width,
                generation,
            )?;
            inner.enforce_limit(&mut files, stored.size_bytes)?;
            Ok(image)
        })
        .await
    }

    async fn read(self: &Arc<Self>, file: SidecarFile, generation: u64) -> Outcome {
        if file.size_bytes > MAX_IMAGE_BYTES {
            return Err(ImageLoadError::Broken);
        }
        let key = file_key(&file);
        let source = source_key(file.source_id);
        let known = || {
            self.store
                .cached_failure(&source)
                .or_else(|| self.store.cached_failure(&key))
        };
        if let Some(error) = known() {
            return Err(error.into());
        }
        let _slot = self.gate.acquire(Some(file.source_id)).await;
        // The source may have been found unreachable while this one queued.
        if let Some(error) = known() {
            return Err(error.into());
        }
        let read = self
            .sources
            .read(file.source_id, &file.path, MAX_IMAGE_BYTES);
        let bytes = match tokio::time::timeout(self.config.fetch_timeout, read)
            .await
            .unwrap_or(Err(SourceReadError::Offline))
        {
            Ok(bytes) => bytes,
            Err(SourceReadError::Offline) => {
                self.store.record_failure(&source, ImageError::Offline);
                return Err(ImageLoadError::Unreachable);
            }
            // A missing file may be back at any moment, so it is not remembered.
            Err(SourceReadError::NotFound) => return Err(ImageLoadError::NotAvailable),
            Err(SourceReadError::TooLarge) => {
                self.store.record_failure(&key, ImageError::TooLarge);
                return Err(ImageLoadError::Broken);
            }
            Err(SourceReadError::Other) => {
                self.store.record_failure(&key, ImageError::Offline);
                return Err(ImageLoadError::Unreachable);
            }
        };
        let failure_key = key.clone();
        self.on_blocking(move |inner| {
            let mut files = lock(&inner.files);
            inner.check_generation(generation)?;
            let stored = inner
                .store
                .store_bytes(&bytes)
                .inspect_err(|error| inner.store.record_failure(&failure_key, error.clone()))?;
            let image = inner.record(CacheTarget::Sidecar(&file), &stored, u32::MAX, generation)?;
            inner.enforce_limit(&mut files, stored.size_bytes)?;
            Ok(image)
        })
        .await
    }

    fn check_generation(&self, generation: u64) -> Result<(), ImageLoadError> {
        if self.generation.load(Ordering::SeqCst) == generation {
            Ok(())
        } else {
            Err(ImageLoadError::Cancelled)
        }
    }

    /// Notes a stored file in the database. The caller holds `files`.
    fn record(
        &self,
        target: CacheTarget<'_>,
        stored: &StoredImage,
        covers_width: u32,
        generation: u64,
    ) -> Result<LoadedImage, ImageLoadError> {
        self.check_generation(generation)?;
        let replaced = self
            .db
            .record_cached_image(
                target,
                CachedFile {
                    relative_path: &stored.relative_path,
                    width: stored.width,
                    height: stored.height,
                    size_bytes: stored.size_bytes,
                    covers_width,
                },
            )
            .map_err(|_| ImageLoadError::Storage)?;
        let replaced: Vec<String> = replaced
            .into_iter()
            .filter(|path| *path != stored.relative_path)
            .collect();
        if self.store.remove(&replaced).is_err() {
            tracing::warn!("could not delete a replaced image");
        }
        Ok(self.loaded(&stored.relative_path, stored.width, stored.height))
    }

    /// Deletes the store's files that are not listed. The caller holds `files`,
    /// so nothing is being written.
    fn delete_unlisted(&self, mut keep: HashSet<String>) -> Result<(), ImageLoadError> {
        // Old enough for the store to consider every file.
        let later = SystemTime::now() + Duration::from_secs(2 * 60 * 60);
        let keep: Vec<String> = keep.drain().collect();
        self.store
            .clean_orphans_at(&keep, later)
            .map(|_| ())
            .map_err(ImageLoadError::from)
    }

    fn referenced_paths(&self) -> Result<HashSet<String>, ImageLoadError> {
        Ok(self
            .db
            .list_local_image_paths()
            .map_err(|_| ImageLoadError::Storage)?
            .into_iter()
            .collect())
    }

    /// Brings the cache back under its limit after `added` bytes arrived.
    fn enforce_limit(&self, files: &mut Files, added: u64) -> Result<(), ImageLoadError> {
        let user = self.user_paths()?;
        let bytes = match files.bytes {
            Some(bytes) => bytes + added,
            None => self.store.disk_usage(&user),
        };
        files.bytes = Some(bytes);
        if bytes <= self.config.max_bytes {
            return Ok(());
        }
        // Order of eviction depends on the times still waiting to be written.
        self.flush();
        let recent: HashSet<String> = {
            let mut state = lock(&self.state);
            let keep_recent = self.config.keep_recent;
            state.recent.retain(|_, used| used.elapsed() < keep_recent);
            state.recent.keys().cloned().collect()
        };
        let mut keep = self.referenced_paths()?;
        keep.extend(recent.iter().cloned());
        self.delete_unlisted(keep)?;
        let evicted = self
            .db
            .evict_images_keeping(self.config.max_bytes / 10 * 9, &recent)
            .map_err(|_| ImageLoadError::Storage)?;
        let paths: Vec<String> = evicted
            .evicted
            .into_iter()
            .filter_map(|image| image.local_path)
            .collect();
        self.store.remove(&paths).map_err(ImageLoadError::from)?;
        files.bytes = Some(self.store.disk_usage(&user));
        Ok(())
    }

    /// Removes files no image uses. Old ones only, as the store sees it.
    fn clean_up(&self) {
        let mut files = lock(&self.files);
        let result = self.referenced_paths().and_then(|known| {
            let known: Vec<String> = known.into_iter().collect();
            self.store
                .clean_orphans(&known)
                .map_err(ImageLoadError::from)?;
            files.bytes = None;
            self.enforce_limit(&mut files, 0)
        });
        if result.is_err() {
            tracing::warn!("could not clean the image cache");
        }
    }
}

/// Runs the start-up cleanup once nothing is being fetched.
async fn clean_up_later(inner: Weak<Inner>, shutdown: CancellationToken) {
    let Some(delay) = inner.upgrade().map(|inner| inner.config.cleanup_delay) else {
        return;
    };
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(delay) => {}
        }
        let Some(inner) = inner.upgrade() else {
            return;
        };
        if lock(&inner.state).jobs.is_empty() {
            let _ = tokio::task::spawn_blocking(move || inner.clean_up()).await;
            return;
        }
    }
}
