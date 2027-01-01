//! Pure-Rust application orchestration layer for Velox.
//!
//! Coordinates the SQLite database, source manager, scan queue, image loader,
//! background media-info prober, and source-backed playback/queue resolution
//! over a single Tokio runtime without any FFI dependency.

pub mod cursor;
pub mod error;
pub mod events;
pub mod images;
pub mod playback;
pub mod quality;
pub mod queue;
pub mod rules;
pub mod scan;
pub mod sources;

mod companions;
mod media_info;
pub mod names;
mod track_memory;

pub use cursor::{cancellable, CoreFolderCursor, CoreSummaryCursor};
pub use error::{CoreError, CoreSourceError};
pub use events::{CoreListener, PROGRESS_INTERVAL};
pub use images::ImageRequest;
pub use playback::open_source_file;
pub use quality::{add_recorded_hdr10_plus, playing_badges};
pub use queue::{
    play_target, queue_contents, PlayTarget, QueueContentsInfo, QueueEntryInfo, QueueItemKind,
};
pub use scan::{library_items, MetadataStatus, ScanFailure, ScanPhase, ScanState};
pub use sources::{CoreConnectAttempt, CoreDraftConnection, CoreSources, DraftInfo, SourceInfo};
pub use velox_sources::{is_disc_path, ServerProblem};

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::runtime::{Builder, Handle, Runtime};
use tokio_util::sync::CancellationToken;
use velox_library::{
    ImageLoadError, ImageLoader, ImageLoaderConfig, LibraryOptions, LibraryPipeline,
    MediaInfoReader, Pull, ServerProgress,
};
use velox_metadata::{TmdbClient, TmdbConfig};
use velox_model::library::SourceKind;
use velox_sources::{
    LocalRoots, SecretStore, SourceManager, SourceManagerConfig, SourceOptions, SourceState,
    SourceStatusInfo, SourceStatusListener,
};
use velox_storage::VeloxDatabase;

use events::EventHub;
use scan::ScanQueue;

/// How old the last full scan must be before an automatic one.
pub const RESCAN_AFTER: Duration = Duration::from_secs(30 * 60);
/// How long closing waits for running scans to record that they stopped.
const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// Changes made together are sent together.
const SEND_AFTER: Duration = Duration::from_millis(200);

/// Configuration for opening [`VeloxCore`].
#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub database_path: String,
    /// Holds offline folder listings and cached images; safe for the system to empty.
    pub cache_dir: String,
    /// Preferred metadata language, for example `zh-CN` or `en-US`.
    pub language: String,
    /// Without a metadata key, build the library from file and folder names.
    pub library_from_names: bool,
}

/// The single application core object shared across all features.
pub struct VeloxCore {
    pub(crate) db: Arc<VeloxDatabase>,
    pub(crate) manager: Arc<SourceManager>,
    pub(crate) pipeline: Arc<LibraryPipeline>,
    pub(crate) handle: Handle,
    pub(crate) events: Arc<EventHub>,
    pub(crate) scans: ScanQueue,
    pub(crate) images: ImageLoader,
    pub(crate) media_info: MediaInfoReader,
    /// Keeps playback state and media servers in step.
    pub(crate) server_progress: Arc<ServerProgress>,
    /// A send is already on its way.
    send_queued: AtomicBool,
    /// Fires when the core closes.
    pub(crate) shutdown: CancellationToken,
    pub(crate) rescan_after: Duration,
    runtime: Mutex<Option<Runtime>>,
    closed: AtomicBool,
    foreground: AtomicBool,
    language: String,
    /// Where metadata comes from; a key and a language are added to it.
    tmdb_defaults: Mutex<TmdbConfig>,
}

impl VeloxCore {
    /// Opens the database, creating it if needed, and starts checking the
    /// sources configured with `check_on_open`.
    pub async fn open(
        config: CoreConfig,
        secret_store: Arc<dyn SecretStore>,
        local_roots: Arc<dyn LocalRoots>,
        listener: Box<dyn CoreListener>,
    ) -> Result<Arc<Self>, CoreError> {
        Self::open_with(config, secret_store, local_roots, listener, RESCAN_AFTER).await
    }

    /// Opens the core with a custom automatic-rescan interval.
    pub async fn open_with(
        config: CoreConfig,
        secret_store: Arc<dyn SecretStore>,
        local_roots: Arc<dyn LocalRoots>,
        listener: Box<dyn CoreListener>,
        rescan_after: Duration,
    ) -> Result<Arc<Self>, CoreError> {
        for (field, value) in [
            ("database_path", &config.database_path),
            ("cache_dir", &config.cache_dir),
        ] {
            if value.trim().is_empty() || value == ":memory:" {
                return Err(CoreError::InvalidArgument {
                    field: field.into(),
                });
            }
        }
        let threads = std::thread::available_parallelism()
            .map_or(2, |count| count.get())
            .clamp(2, 4);
        let runtime = Builder::new_multi_thread()
            .worker_threads(threads)
            .thread_name("velox-core")
            .enable_all()
            .build()
            .map_err(|_| CoreError::Storage)?;
        let handle = runtime.handle().clone();
        let owner = RuntimeOwner(Some(runtime));
        let build_handle = handle.clone();
        let shared = handle
            .spawn(async move {
                let database_path = config.database_path.clone();
                let db = tokio::task::spawn_blocking(move || open_database(&database_path))
                    .await
                    .map_err(|_| CoreError::Storage)??;
                let db = Arc::new(db);
                let events = EventHub::spawn(listener).map_err(|_| CoreError::Storage)?;
                let manager = SourceManager::new_with_real_clock(
                    Arc::clone(&db),
                    secret_store,
                    local_roots,
                    SourceManagerConfig::default().with_cache_dir(&config.cache_dir),
                );
                let images = ImageLoader::new(
                    Arc::clone(&db),
                    Arc::new(images::SourceFiles(Arc::clone(&manager))),
                    ImageLoaderConfig::new(PathBuf::from(&config.cache_dir).join("images")),
                    build_handle.clone(),
                );
                let media_info = MediaInfoReader::new(
                    Arc::clone(&db),
                    Arc::new(media_info::SourceFileSystems(Arc::clone(&manager))),
                    images.playing(),
                    &build_handle,
                );
                Ok::<_, CoreError>(Arc::new(VeloxCore {
                    server_progress: ServerProgress::new(Arc::clone(&db)),
                    send_queued: AtomicBool::new(false),
                    images,
                    media_info,
                    pipeline: LibraryPipeline::new(
                        Arc::clone(&db),
                        LibraryOptions {
                            library_from_names: config.library_from_names,
                            ..Default::default()
                        },
                    ),
                    db,
                    manager,
                    handle: build_handle,
                    events,
                    scans: ScanQueue::default(),
                    shutdown: CancellationToken::new(),
                    rescan_after,
                    runtime: Mutex::new(None),
                    closed: AtomicBool::new(false),
                    foreground: AtomicBool::new(true),
                    language: config.language,
                    tmdb_defaults: Mutex::new(TmdbConfig::default()),
                }))
            })
            .await
            .map_err(|_| CoreError::Storage)??;
        let mut owner = owner;
        *shared
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = owner.0.take();

        let events = Arc::downgrade(&shared.events);
        shared
            .db
            .set_revision_listener(Some(Arc::new(move |revision| {
                if let Some(events) = events.upgrade() {
                    events.library_changed(revision);
                }
            })));
        shared
            .manager
            .set_status_listener(Some(Arc::new(StatusForwarder(Arc::downgrade(&shared)))));
        let weak = Arc::downgrade(&shared);
        shared.db.set_server_progress_hook(Some(Arc::new(move || {
            if let Some(core) = weak.upgrade() {
                core.progress_changed();
            }
        })));
        shared.handle.spawn(check_on_open(Arc::clone(&shared)));
        // Left unsent by the last run, and whatever changed since.
        shared.sync_servers(Pull::OnReturn);
        Ok(shared)
    }

    pub fn db(&self) -> &Arc<VeloxDatabase> {
        &self.db
    }

    pub fn manager(&self) -> &Arc<SourceManager> {
        &self.manager
    }

    pub fn pipeline(&self) -> &Arc<LibraryPipeline> {
        &self.pipeline
    }

    pub fn images(&self) -> &ImageLoader {
        &self.images
    }

    pub fn media_info(&self) -> &MediaInfoReader {
        &self.media_info
    }

    pub fn runtime_handle(&self) -> &Handle {
        &self.handle
    }

    pub fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn tmdb_defaults(&self) -> TmdbConfig {
        self.tmdb_defaults
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_tmdb_defaults(&self, config: TmdbConfig) {
        *self
            .tmdb_defaults
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
    }

    pub fn request_scan(self: &Arc<Self>, source_id: u64, path: Option<String>) {
        scan::request(self, source_id, path);
    }

    pub fn forget_source(self: &Arc<Self>, source_id: u64) {
        scan::forget(self, source_id);
        self.events.forget(source_id);
    }

    pub fn notify_source_changed(&self, status: SourceStatusInfo) {
        self.events.source_changed(status);
    }

    pub fn sources(self: &Arc<Self>) -> CoreSources {
        CoreSources::new(Arc::clone(self))
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn is_foreground(&self) -> bool {
        self.foreground.load(Ordering::SeqCst)
    }

    pub fn is_scan_idle(&self) -> bool {
        self.scans.is_idle()
    }

    /// Runs `work` on the core runtime; the caller's thread only waits.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, CoreSourceError>> + Send + 'static,
    ) -> Result<T, CoreSourceError> {
        if self.is_closed() {
            return Err(CoreSourceError::Closed);
        }
        let shutdown = self.shutdown.clone();
        let task = self.handle.spawn(async move {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => Err(CoreSourceError::Closed),
                result = work => result,
            }
        });
        match task.await {
            Ok(result) => result,
            Err(_) if self.is_closed() => Err(CoreSourceError::Closed),
            Err(_) => Err(CoreSourceError::Other),
        }
    }

    /// Tell the core when the app enters or leaves the foreground.
    pub fn set_foreground(self: &Arc<Self>, foreground: bool) {
        if self.is_closed() {
            return;
        }
        let previous = self.foreground.swap(foreground, Ordering::SeqCst);
        self.manager.set_foreground(foreground);
        self.media_info.set_foreground(foreground);
        if foreground && !previous {
            self.sync_servers(Pull::OnReturn);
            let core = Arc::clone(self);
            let handle = core.handle.clone();
            handle.spawn(async move {
                let Ok(statuses) = core.manager.list_sources().await else {
                    return;
                };
                for status in statuses {
                    scan::consider_auto(Arc::clone(&core), status.source_id).await;
                }
            });
        }
    }

    pub fn on_network_changed(&self) {
        if !self.is_closed() {
            self.images.network_changed();
            self.manager.on_network_changed();
        }
    }

    /// Sets or clears the metadata service key. The core does not store it.
    pub fn set_metadata_key(&self, key: Option<String>) -> Result<(), CoreError> {
        if self.is_closed() {
            return Err(CoreError::Closed);
        }
        let client = match key.filter(|key| !key.trim().is_empty()) {
            Some(credential) => {
                let config = TmdbConfig {
                    credential,
                    language: self.language.clone(),
                    ..self.tmdb_defaults()
                };
                Some(
                    TmdbClient::new(config).map_err(|_| CoreError::InvalidArgument {
                        field: "key".into(),
                    })?,
                )
            }
            None => None,
        };
        self.pipeline.set_tmdb(client);
        Ok(())
    }

    /// Scans a source, or one folder of it. Progress arrives on the listener.
    pub fn start_scan(
        self: &Arc<Self>,
        source_id: u64,
        path: Option<String>,
    ) -> Result<(), CoreSourceError> {
        if self.is_closed() {
            return Err(CoreSourceError::Closed);
        }
        scan::request(self, source_id, path);
        Ok(())
    }

    /// Cancels the running and queued scans of a source.
    pub fn cancel_scan(self: &Arc<Self>, source_id: u64) {
        scan::cancel(self, source_id);
    }

    /// Sends a media server what changed here and, as `pull` says, reads what
    /// changed there. Returns at once.
    pub(crate) fn sync_server(self: &Arc<Self>, source_id: u64, pull: Pull) {
        if self.is_closed() {
            return;
        }
        let core = Arc::clone(self);
        self.handle.spawn(async move {
            let sync = core
                .server_progress
                .sync_source(&core.manager, source_id, pull);
            tokio::select! {
                biased;
                _ = core.shutdown.cancelled() => {}
                result = sync => {
                    if result.is_err() {
                        tracing::debug!(source_id, "progress was not synced");
                    }
                }
            }
        });
    }

    /// [`Self::sync_server`] for every media server source.
    pub(crate) fn sync_servers(self: &Arc<Self>, pull: Pull) {
        let core = Arc::clone(self);
        self.handle.spawn(async move {
            let db = Arc::clone(&core.db);
            let Ok(Ok(sources)) = tokio::task::spawn_blocking(move || db.list_sources()).await
            else {
                return;
            };
            for source in sources {
                if matches!(source.kind, SourceKind::Jellyfin | SourceKind::Emby) {
                    core.sync_server(source.id, pull);
                }
            }
        });
    }

    /// Sends the changes marked by the database, gathering those that come
    /// together.
    fn progress_changed(self: &Arc<Self>) {
        if self.is_closed() || self.send_queued.swap(true, Ordering::SeqCst) {
            return;
        }
        let core = Arc::clone(self);
        self.handle.spawn(async move {
            tokio::time::sleep(SEND_AFTER).await;
            core.send_queued.store(false, Ordering::SeqCst);
            core.sync_servers(Pull::Never);
        });
    }

    /// Evaluates whether `source_id` is due for an automatic scan.
    pub async fn consider_auto_scan(self: &Arc<Self>, source_id: u64) {
        scan::consider_auto(Arc::clone(self), source_id).await;
    }

    /// The latest scan state of every source scanned since opening.
    pub fn scan_states(&self) -> Vec<ScanState> {
        self.scans.states()
    }

    /// Prioritizes background media info probing for the given files.
    pub fn read_media_info(&self, file_ids: Vec<u64>) {
        if !self.is_closed() {
            self.media_info.request(file_ids);
        }
    }

    /// Limits background media info reading from servers when on a metered network.
    pub fn set_network_metered(&self, metered: bool) {
        if !self.is_closed() {
            self.media_info.set_metered(metered);
        }
    }

    /// Creates a cancellable artwork request.
    pub fn image_request(&self, image_id: u64, min_width_px: u32) -> ImageRequest {
        ImageRequest::new(self.images.clone(), image_id, min_width_px)
    }

    /// Bytes the cached images take on disk.
    pub async fn image_cache_size(&self) -> Result<u64, ImageLoadError> {
        if self.is_closed() {
            return Err(ImageLoadError::Closed);
        }
        self.images.cache_size().await
    }

    /// Deletes every cached image.
    pub async fn clear_image_cache(&self) -> Result<(), ImageLoadError> {
        self.images.clear().await
    }

    /// Never blocks, and is safe on any thread including the core's own.
    pub fn shutdown(self: &Arc<Self>) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.events.stop();
        self.db.set_revision_listener(None);
        let scanning = !self.scans.is_idle();
        self.scans.cancel_all();
        self.images.close();
        self.media_info.close();
        self.shutdown.cancel();
        self.manager.set_status_listener(None);
        let Some(runtime) = self
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        else {
            return;
        };
        let core = Arc::clone(self);
        // Dropping a runtime blocks, so another thread does it. If that thread
        // cannot start, dropping the closure still shuts the runtime down.
        let runtime = RuntimeOwner(Some(runtime));
        let spawned = std::thread::Builder::new()
            .name("velox-core-close".into())
            .spawn(move || {
                let mut runtime = runtime;
                let Some(runtime) = runtime.0.take() else {
                    return;
                };
                core.images.flush();
                core.media_info.flush();
                if scanning {
                    runtime.block_on(async {
                        let _ = tokio::time::timeout(CLOSE_GRACE, async {
                            while !core.scans.is_idle() {
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                            // The pipeline records the cancelled scan just
                            // after it answers.
                            tokio::time::sleep(Duration::from_millis(200)).await;
                        })
                        .await;
                    });
                }
                runtime.shutdown_timeout(CLOSE_GRACE);
            });
        if spawned.is_err() {
            tracing::error!("could not start the core close thread");
        }
    }
}

/// Shuts a runtime down without blocking when dropped.
struct RuntimeOwner(Option<Runtime>);

impl Drop for RuntimeOwner {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// Forwards source status changes and starts automatic scans.
struct StatusForwarder(Weak<VeloxCore>);

impl SourceStatusListener for StatusForwarder {
    fn on_source_status(&self, status: SourceStatusInfo) {
        let Some(core) = self.0.upgrade() else {
            return;
        };
        let online = status.state.is_online();
        let source_id = status.source_id;
        if online {
            core.sync_server(source_id, Pull::IfDue);
        }
        // A recheck in progress changes nothing yet.
        if status.state != SourceState::Connecting {
            core.media_info.set_online(source_id, online);
        }
        core.events.source_changed(status);
        if online {
            let handle = core.handle.clone();
            handle.spawn(scan::consider_auto(core, source_id));
        }
    }
}

/// Contacts the sources that asked to be checked on open, four at a time.
async fn check_on_open(core: Arc<VeloxCore>) {
    let db = Arc::clone(&core.db);
    let Ok(Ok(sources)) = tokio::task::spawn_blocking(move || db.list_sources()).await else {
        return;
    };
    let ids: Vec<u64> = sources
        .iter()
        .filter(|source| SourceOptions::from_json_str(&source.options).check_on_open)
        .map(|source| source.id)
        .collect();
    for chunk in ids.chunks(4) {
        let checks: Vec<_> = chunk
            .iter()
            .map(|&id| {
                let manager = Arc::clone(&core.manager);
                tokio::spawn(async move {
                    let _ = manager.check(id, false).await;
                })
            })
            .collect();
        for check in checks {
            let _ = check.await;
        }
    }
}

fn open_database(path: &str) -> Result<VeloxDatabase, CoreError> {
    let path = PathBuf::from(path);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|_| CoreError::Storage)?;
        }
    }
    VeloxDatabase::open(&path).map_err(|_| CoreError::Storage)
}

#[cfg(test)]
mod server_progress_tests;
