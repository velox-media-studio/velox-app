#[path = "../tests/common/time_limit.rs"]
mod time_limit;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use time_limit::time_limit;

use bytes::Bytes;
use velox_model::library::{FolderKind, LibraryFolderRule, SourceInput, SourceKind};
use velox_protocol::source::BoxFuture;
use velox_protocol::{DirEntries, DirEntry, EntryKind, FileSystem, MediaSource, ProtocolError};
use velox_storage::VeloxDatabase;

use crate::backend::{BackendFactory, BackendSpec, BuiltFs};
use crate::clock::FakeClock;
use crate::error::SourceError;
use crate::manager::{SourceManager, SourceManagerConfig};
use crate::options::LoginMethod;
use crate::secret::MemorySecretStore;

struct OkFs;

impl FileSystem for OkFs {
    fn list<'a>(&'a self, _path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move {
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            let _ = tx
                .send(Ok(vec![DirEntry {
                    name: "a.mkv".into(),
                    path: "a.mkv".into(),
                    kind: EntryKind::File,
                    size: Some(1),
                    modified: None,
                    etag: None,
                    hidden: None,
                    symlink: false,
                }]))
                .await;
            Ok(DirEntries::from_receiver(rx, Arc::new(AtomicU64::new(0))))
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move {
            Ok(DirEntry {
                name: "a.mkv".into(),
                path: path.into(),
                kind: EntryKind::File,
                size: Some(1),
                modified: None,
                etag: None,
                hidden: None,
                symlink: false,
            })
        })
    }

    fn open<'a>(
        &'a self,
        _path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move { Err(ProtocolError::Unsupported("open".into())) })
    }

    fn read_small<'a>(
        &'a self,
        _path: &'a str,
        _max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move { Err(ProtocolError::Unsupported("read".into())) })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move { Ok(()) })
    }
}

type Gate = (
    std::sync::mpsc::SyncSender<()>,
    std::sync::mpsc::Receiver<()>,
);

struct PauseFactory {
    gate: Mutex<Option<Gate>>,
    armed: AtomicBool,
    builds: AtomicUsize,
}

impl BackendFactory for PauseFactory {
    fn build(&self, spec: &BackendSpec) -> Result<BuiltFs, SourceError> {
        self.builds.fetch_add(1, Ordering::SeqCst);
        if self.armed.swap(false, Ordering::SeqCst) {
            let gate = self.gate.lock().unwrap().take();
            if let Some((started, release)) = gate {
                let _ = started.send(());
                let _ = release.recv();
            }
        }
        Ok(BuiltFs {
            fs: Arc::new(OkFs),
            real_path: None,
            guard: None,
            encrypted: false,
            canonical_address: spec.address.clone(),
            login_method: Some(LoginMethod::Local),
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn generation_and_shared_swap_atomically_under_paused_factory() {
    let _limit = time_limit();
    let db = Arc::new(VeloxDatabase::open(":memory:").unwrap());
    let input = SourceInput {
        kind: SourceKind::Webdav,
        name: "NAS".into(),
        address: "https://nas.example/dav/".into(),
        options: crate::SourceOptions {
            trusted_cert_fingerprints: vec!["x".repeat(32); 20_000],
            ..Default::default()
        }
        .to_json_string(),
        credential_ref: None,
    };
    let rules = vec![LibraryFolderRule {
        path: String::new(),
        included: true,
        kind: FolderKind::Auto,
    }];
    let id = db
        .create_source_with_library_folders(&input, &rules)
        .unwrap()
        .id;
    let factory = Arc::new(PauseFactory {
        gate: Mutex::new(None),
        armed: AtomicBool::new(false),
        builds: AtomicUsize::new(0),
    });
    let clock = FakeClock::new(1_700_000_000);
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        crate::PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock),
        factory.clone(),
    );
    let runtime = manager.inner.runtime_entry(id);
    // Seed the initial connection.
    let _ = manager.file_system(id).list("").await.unwrap();

    for round in 0..24u64 {
        manager.inner.invalidate_for_network(&runtime);
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
        *factory.gate.lock().unwrap() = Some((started_tx, release_rx));
        factory.armed.store(true, Ordering::SeqCst);
        let inner = Arc::clone(&manager.inner);
        let runtime_clone = Arc::clone(&runtime);
        let build = tokio::spawn(async move { inner.build_or_get_shared(&runtime_clone).await });
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();

        let delay = Duration::from_micros((round * 73) % 1800);
        let inner = Arc::clone(&manager.inner);
        let runtime_inv = Arc::clone(&runtime);
        let invalidator = std::thread::spawn(move || {
            std::thread::sleep(delay);
            inner.invalidate_for_network(&runtime_inv);
        });
        release_tx.send(()).unwrap();
        invalidator.join().unwrap();
        let _ = build.await.unwrap();
        manager
            .file_system(id)
            .list("")
            .await
            .map_err(|error| format!("list failed after interleaving: {error:?}"))
            .unwrap();
    }
    assert!(factory.builds.load(Ordering::SeqCst) >= 1);
}

struct PendingFs;

impl FileSystem for PendingFs {
    fn list<'a>(&'a self, _path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move { std::future::pending::<Result<DirEntries, ProtocolError>>().await })
    }
    fn stat<'a>(&'a self, _path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move { Err(ProtocolError::Unsupported("stat".into())) })
    }
    fn open<'a>(
        &'a self,
        _path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move { Err(ProtocolError::Unsupported("open".into())) })
    }
    fn read_small<'a>(
        &'a self,
        _path: &'a str,
        _max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move { Err(ProtocolError::Unsupported("read".into())) })
    }
    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move { Ok(()) })
    }
}

struct PendingFactory;

impl BackendFactory for PendingFactory {
    fn build(&self, spec: &BackendSpec) -> Result<BuiltFs, SourceError> {
        Ok(BuiltFs {
            fs: Arc::new(PendingFs),
            real_path: None,
            guard: None,
            encrypted: false,
            canonical_address: spec.address.clone(),
            login_method: Some(LoginMethod::Local),
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_deadline_does_not_wait_for_pending_cache_write() {
    let _limit = time_limit();
    let db = Arc::new(VeloxDatabase::open(":memory:").unwrap());
    let input = SourceInput {
        kind: SourceKind::Webdav,
        name: "NAS".into(),
        address: "https://nas.example/dav/".into(),
        options: String::new(),
        credential_ref: None,
    };
    let rules = vec![LibraryFolderRule {
        path: String::new(),
        included: true,
        kind: FolderKind::Auto,
    }];
    let id = db
        .create_source_with_library_folders(&input, &rules)
        .unwrap()
        .id;
    let cache_dir = std::env::temp_dir().join(format!(
        "velox-review-cache-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&cache_dir).unwrap();
    let cache = crate::cache::DirectoryCache::new(&cache_dir);
    cache
        .store_raw_at(id, "", &[], false, 1_700_000_000)
        .await
        .unwrap();
    let clock = FakeClock::new(1_700_000_000);
    let config = SourceManagerConfig {
        cache_dir: Some(cache_dir.clone()),
        ..Default::default()
    };
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        crate::PathLocalRoots::boxed(),
        config,
        Arc::new(clock.clone()),
        Arc::new(PendingFactory),
    );
    // Make the manager's own cache instance hold a pending write for the path.
    let managed_cache = manager.inner.cache.as_ref().unwrap();
    let guard = managed_cache.begin_write(id, "");
    let mut cursor = manager
        .open_folder(id, "", crate::FolderQuery::default())
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while clock.sleepers_in(Duration::from_millis(300)) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for the browse worker to sleep"
        );
        tokio::task::yield_now().await;
    }
    clock.advance(Duration::from_millis(300));
    let snapshot = tokio::time::timeout(Duration::from_secs(30), cursor.next())
        .await
        .expect("browse waited for pending cache write")
        .unwrap()
        .unwrap();
    assert!(!snapshot.stale);
    drop(cursor);
    drop(guard);
    let _ = std::fs::remove_dir_all(&cache_dir);
}

struct GateClock {
    epoch: i64,
    block_epoch: AtomicBool,
    block_mono: AtomicBool,
    epoch_started: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
    epoch_release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    mono_started: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
    mono_release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl GateClock {
    fn new(epoch: i64) -> Arc<Self> {
        Arc::new(Self {
            epoch,
            block_epoch: AtomicBool::new(false),
            block_mono: AtomicBool::new(false),
            epoch_started: Mutex::new(None),
            epoch_release: Mutex::new(None),
            mono_started: Mutex::new(None),
            mono_release: Mutex::new(None),
        })
    }

    fn arm_epoch(
        &self,
    ) -> (
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::SyncSender<()>,
    ) {
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
        *self.epoch_started.lock().unwrap() = Some(started_tx);
        *self.epoch_release.lock().unwrap() = Some(release_rx);
        self.block_epoch.store(true, Ordering::SeqCst);
        (started_rx, release_tx)
    }

    fn arm_mono(
        &self,
    ) -> (
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::SyncSender<()>,
    ) {
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
        *self.mono_started.lock().unwrap() = Some(started_tx);
        *self.mono_release.lock().unwrap() = Some(release_rx);
        self.block_mono.store(true, Ordering::SeqCst);
        (started_rx, release_tx)
    }
}

impl crate::clock::Clock for GateClock {
    fn now_epoch_sec(&self) -> i64 {
        if self.block_epoch.swap(false, Ordering::SeqCst) {
            if let Some(tx) = self.epoch_started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.epoch_release.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
        self.epoch
    }

    fn now_monotonic(&self) -> Duration {
        if self.block_mono.swap(false, Ordering::SeqCst) {
            if let Some(tx) = self.mono_started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.mono_release.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
        Duration::ZERO
    }

    fn sleep_until(&self, _target: Duration) -> BoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}

fn gate_manager(clock: Arc<GateClock>) -> (Arc<SourceManager>, u64) {
    let db = Arc::new(VeloxDatabase::open(":memory:").unwrap());
    let input = SourceInput {
        kind: SourceKind::Webdav,
        name: "NAS".into(),
        address: "https://nas.example/dav/".into(),
        options: String::new(),
        credential_ref: None,
    };
    let rules = vec![LibraryFolderRule {
        path: String::new(),
        included: true,
        kind: FolderKind::Auto,
    }];
    let id = db
        .create_source_with_library_folders(&input, &rules)
        .unwrap()
        .id;
    let factory = Arc::new(PauseFactory {
        gate: Mutex::new(None),
        armed: AtomicBool::new(false),
        builds: AtomicUsize::new(0),
    });
    let manager = SourceManager::with_factory(
        db,
        MemorySecretStore::new(),
        crate::PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        clock,
        factory,
    );
    (manager, id)
}

#[allow(clippy::await_holding_lock)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_generation_state_writes_are_ignored_under_state_lock() {
    let _limit = time_limit();
    use crate::manager::SourceState;

    // set_wrong_secret waits on the clock after its old generation check.
    let clock = GateClock::new(1_700_000_000);
    let (manager, id) = gate_manager(clock.clone());
    let runtime = manager.inner.runtime_entry(id);
    let generation = runtime.generation();
    let guard = runtime.state.lock().unwrap();
    let (started_rx, release_tx) = clock.arm_mono();
    let inner = Arc::clone(&manager.inner);
    let runtime_clone = Arc::clone(&runtime);
    let task = tokio::spawn(async move {
        inner.set_wrong_secret(&runtime_clone, generation).await;
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    let _ = runtime.bump_generation_and_take_shared();
    release_tx.send(()).unwrap();
    drop(guard);
    task.await.unwrap();
    {
        let state = runtime.state.lock().unwrap();
        assert!(!state.blocked, "stale generation set blocked");
        assert_ne!(state.status, SourceState::WrongPassword);
    }

    // set_status_only waits on the clock after its old generation check.
    let clock = GateClock::new(1_700_000_000);
    let (manager, id) = gate_manager(clock.clone());
    let runtime = manager.inner.runtime_entry(id);
    runtime.state.lock().unwrap().status = SourceState::Online;
    let generation = runtime.generation();
    let guard = runtime.state.lock().unwrap();
    let (started_rx, release_tx) = clock.arm_mono();
    let inner = Arc::clone(&manager.inner);
    let runtime_clone = Arc::clone(&runtime);
    let task = tokio::spawn(async move {
        inner
            .set_status_only(
                &runtime_clone,
                generation,
                SourceState::Offline,
                Some(false),
                true,
                false,
            )
            .await
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    let _ = runtime.bump_generation_and_take_shared();
    release_tx.send(()).unwrap();
    drop(guard);
    assert!(!task.await.unwrap());
    {
        let state = runtime.state.lock().unwrap();
        assert_eq!(state.status, SourceState::Online);
        assert!(state.next_offline_retry_mono.is_none());
    }

    // mark_online waits on the clock after its old generation check.
    let clock = GateClock::new(1_700_000_000);
    let (manager, id) = gate_manager(clock.clone());
    let runtime = manager.inner.runtime_entry(id);
    runtime.state.lock().unwrap().status = SourceState::Offline;
    let generation = runtime.generation();
    let guard = runtime.state.lock().unwrap();
    let (started_rx, release_tx) = clock.arm_epoch();
    let inner = Arc::clone(&manager.inner);
    let runtime_clone = Arc::clone(&runtime);
    let task = tokio::spawn(async move { inner.mark_online(&runtime_clone, generation).await });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    let _ = runtime.bump_generation_and_take_shared();
    release_tx.send(()).unwrap();
    drop(guard);
    assert!(!task.await.unwrap());
    {
        let state = runtime.state.lock().unwrap();
        assert_eq!(state.status, SourceState::Offline);
        assert!(state.last_connected_at_epoch_sec.is_none());
    }
}
