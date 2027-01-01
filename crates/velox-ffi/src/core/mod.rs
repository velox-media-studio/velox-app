//! The single object the native apps open: sources, scanning and the library
//! over one database and one runtime.
//!
//! See `docs/design/native-core.md`.

mod companions;
mod connect;
mod cursor;
mod errors;
mod events;
mod images;
mod matching;
mod media_info;
mod platform;
mod playback;
mod queue;
mod scan;
mod sources;
mod sync;
mod track_memory;
mod types;

pub use errors::*;
pub use events::FfiCoreListener;
pub use matching::*;
pub use platform::*;
pub use queue::*;
pub use sources::FfiSources;
pub use sync::*;
pub use types::*;

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::runtime::{Builder, Handle, Runtime};
use tokio_util::sync::CancellationToken;
use velox_library::{
    ImageLoader, ImageLoaderConfig, LibraryOptions, LibraryPipeline, MediaInfoReader,
};
use velox_metadata::{TmdbClient, TmdbConfig};
use velox_sources::{
    SourceManager, SourceManagerConfig, SourceOptions, SourceState, SourceStatusInfo,
    SourceStatusListener,
};
use velox_storage::VeloxDatabase;

use crate::library::FfiLibrary;
use events::EventHub;
use platform::{LocalRootsAdapter, SecretStoreAdapter};
use scan::ScanQueue;

/// How old the last full scan must be before an automatic one.
const RESCAN_AFTER: Duration = Duration::from_secs(30 * 60);
/// How long closing waits for running scans to record that they stopped.
const CLOSE_GRACE: Duration = Duration::from_secs(5);

pub(crate) struct CoreShared {
    pub(crate) db: Arc<VeloxDatabase>,
    pub(crate) manager: Arc<SourceManager>,
    pub(crate) pipeline: Arc<LibraryPipeline>,
    pub(crate) handle: Handle,
    pub(crate) events: Arc<EventHub>,
    pub(crate) scans: ScanQueue,
    pub(crate) sync: sync::SyncHub,
    pub(crate) images: ImageLoader,
    pub(crate) media_info: MediaInfoReader,
    /// Fires when the core closes.
    pub(crate) shutdown: CancellationToken,
    pub(crate) rescan_after: Duration,
    runtime: Mutex<Option<Runtime>>,
    closed: AtomicBool,
    foreground: AtomicBool,
    language: String,
    /// Where metadata comes from; a key and a language are added to it.
    pub(crate) tmdb_defaults: Mutex<TmdbConfig>,
}

impl CoreShared {
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub(crate) fn is_foreground(&self) -> bool {
        self.foreground.load(Ordering::SeqCst)
    }

    /// Runs `work` on the core runtime; the caller's thread only waits.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, FfiSourceError>> + Send + 'static,
    ) -> Result<T, FfiSourceError> {
        if self.is_closed() {
            return Err(FfiSourceError::Closed);
        }
        let shutdown = self.shutdown.clone();
        let task = self.handle.spawn(async move {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => Err(FfiSourceError::Closed),
                result = work => result,
            }
        });
        match task.await {
            Ok(result) => result,
            Err(_) if self.is_closed() => Err(FfiSourceError::Closed),
            Err(_) => Err(FfiSourceError::Other),
        }
    }

    /// Never blocks, and is safe on any thread including the core's own.
    fn close(self: &Arc<Self>) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.events.stop();
        self.sync.stop();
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
struct StatusForwarder(Weak<CoreShared>);

impl SourceStatusListener for StatusForwarder {
    fn on_source_status(&self, status: SourceStatusInfo) {
        let Some(core) = self.0.upgrade() else {
            return;
        };
        let online = status.state.is_online();
        let source_id = status.source_id;
        // A recheck in progress changes nothing yet.
        if status.state != SourceState::Connecting {
            core.media_info.set_online(source_id, online);
        }
        core.events.source_changed(status.into());
        if online {
            let handle = core.handle.clone();
            handle.spawn(scan::consider_auto(core, source_id));
        }
    }
}

/// Contacts the sources that asked to be checked on open, four at a time.
async fn check_on_open(core: Arc<CoreShared>) {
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

fn open_database(path: &str) -> Result<VeloxDatabase, FfiCoreError> {
    let path = PathBuf::from(path);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|_| FfiCoreError::Storage)?;
        }
    }
    VeloxDatabase::open(&path).map_err(|_| FfiCoreError::Storage)
}

/// The app's one core object. Keep it alive for as long as the app uses
/// anything obtained from it.
#[derive(uniffi::Object)]
pub struct FfiCore {
    shared: Arc<CoreShared>,
    library: Arc<FfiLibrary>,
    sources: Arc<FfiSources>,
    matching: Arc<FfiMatching>,
}

impl FfiCore {
    async fn open_with(
        config: FfiCoreConfig,
        secret_store: Box<dyn FfiSecretStore>,
        local_roots: Box<dyn FfiLocalRoots>,
        listener: Box<dyn FfiCoreListener>,
        rescan_after: Duration,
    ) -> Result<Arc<Self>, FfiCoreError> {
        for (field, value) in [
            ("database_path", &config.database_path),
            ("cache_dir", &config.cache_dir),
        ] {
            if value.trim().is_empty() || value == ":memory:" {
                return Err(FfiCoreError::InvalidArgument {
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
            .map_err(|_| FfiCoreError::Storage)?;
        let handle = runtime.handle().clone();
        let owner = RuntimeOwner(Some(runtime));
        let build_handle = handle.clone();
        let shared = handle
            .spawn(async move {
                let database_path = config.database_path.clone();
                let db = tokio::task::spawn_blocking(move || open_database(&database_path))
                    .await
                    .map_err(|_| FfiCoreError::Storage)??;
                let db = Arc::new(db);
                let events = EventHub::spawn(listener).map_err(|_| FfiCoreError::Storage)?;
                let manager = SourceManager::new_with_real_clock(
                    Arc::clone(&db),
                    Arc::new(SecretStoreAdapter(secret_store)),
                    Arc::new(LocalRootsAdapter(Arc::from(local_roots))),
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
                Ok::<_, FfiCoreError>(Arc::new(CoreShared {
                    images,
                    media_info,
                    pipeline: LibraryPipeline::new(Arc::clone(&db), LibraryOptions::default()),
                    sync: sync::SyncHub::new(Arc::clone(&db)),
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
            .map_err(|_| FfiCoreError::Storage)??;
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
        shared.handle.spawn(check_on_open(Arc::clone(&shared)));
        Ok(Arc::new(Self {
            library: FfiLibrary::shared(Arc::clone(&shared.db), shared.handle.clone()),
            sources: Arc::new(FfiSources {
                core: Arc::clone(&shared),
            }),
            matching: FfiMatching::new(Arc::clone(&shared)),
            shared,
        }))
    }
}

#[uniffi::export]
impl FfiCore {
    /// Opens the database, creating it if needed, and starts checking the
    /// sources that are checked on open. The app starts in the foreground.
    #[uniffi::constructor]
    pub async fn open(
        config: FfiCoreConfig,
        secret_store: Box<dyn FfiSecretStore>,
        local_roots: Box<dyn FfiLocalRoots>,
        listener: Box<dyn FfiCoreListener>,
    ) -> Result<Arc<Self>, FfiCoreError> {
        Self::open_with(config, secret_store, local_roots, listener, RESCAN_AFTER).await
    }

    /// The library over the same database.
    pub fn library(&self) -> Arc<FfiLibrary> {
        Arc::clone(&self.library)
    }

    pub fn sources(&self) -> Arc<FfiSources> {
        Arc::clone(&self.sources)
    }

    /// Sync between devices.
    pub fn sync(&self) -> Arc<FfiSync> {
        Arc::new(FfiSync {
            core: Arc::clone(&self.shared),
        })
    }

    /// Tell the core when the app enters or leaves the foreground. Nothing
    /// starts by itself in the background.
    pub fn set_foreground(&self, foreground: bool) {
        let core = &self.shared;
        if core.is_closed() {
            return;
        }
        let previous = core.foreground.swap(foreground, Ordering::SeqCst);
        core.manager.set_foreground(foreground);
        core.media_info.set_foreground(foreground);
        if foreground && !previous {
            let core = Arc::clone(core);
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
        if !self.shared.is_closed() {
            self.shared.images.network_changed();
            self.shared.manager.on_network_changed();
        }
    }

    /// Sets or clears the metadata service key. The core does not store it.
    pub fn set_metadata_key(&self, key: Option<String>) -> Result<(), FfiCoreError> {
        if self.shared.is_closed() {
            return Err(FfiCoreError::Closed);
        }
        let client = match key.filter(|key| !key.trim().is_empty()) {
            Some(credential) => {
                let config = TmdbConfig {
                    credential,
                    language: self.shared.language.clone(),
                    ..self
                        .shared
                        .tmdb_defaults
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clone()
                };
                Some(
                    TmdbClient::new(config).map_err(|_| FfiCoreError::InvalidArgument {
                        field: "key".into(),
                    })?,
                )
            }
            None => None,
        };
        self.shared.pipeline.set_tmdb(client);
        Ok(())
    }

    /// Scans a source, or one folder of it. Progress arrives on the listener.
    pub fn start_scan(&self, source_id: u64, path: Option<String>) -> Result<(), FfiSourceError> {
        if self.shared.is_closed() {
            return Err(FfiSourceError::Closed);
        }
        scan::request(&self.shared, source_id, path);
        Ok(())
    }

    /// Cancels the running and queued scans of a source.
    pub fn cancel_scan(&self, source_id: u64) {
        scan::cancel(&self.shared, source_id);
    }

    /// The latest scan state of every source scanned since opening.
    pub fn scan_states(&self) -> Vec<FfiScanState> {
        self.shared.scans.states()
    }

    /// Cancels everything and stops callbacks. Returns at once; later calls
    /// fail with `Closed`. Releasing the object does the same. Not called
    /// `close`, which Kotlin already has on every object to release it.
    pub fn shutdown(&self) {
        self.shared.close();
    }
}

impl Drop for FfiCore {
    fn drop(&mut self) {
        self.shared.close();
    }
}

#[cfg(test)]
mod tests;
