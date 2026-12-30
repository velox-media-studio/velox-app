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
    runtime.bump_generation();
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
    runtime.bump_generation();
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
    runtime.bump_generation();
    release_tx.send(()).unwrap();
    drop(guard);
    assert!(!task.await.unwrap());
    {
        let state = runtime.state.lock().unwrap();
        assert_eq!(state.status, SourceState::Offline);
        assert!(state.last_connected_at_epoch_sec.is_none());
    }
}

// An older operation must not overwrite the result of a newer one. Each test
// stops the older one between two steps and lets the newer one run.

use crate::manager::{SourceRuntime, SourceState};

#[derive(Default)]
struct CheckedFs {
    fails: bool,
    hang: AtomicBool,
    finished: AtomicBool,
}

impl FileSystem for CheckedFs {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        OkFs.list(path)
    }
    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move { OkFs.stat(path).await })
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
        Box::pin(async move {
            if self.hang.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            for _ in 0..3 {
                tokio::task::yield_now().await;
            }
            self.finished.store(true, Ordering::SeqCst);
            if self.fails {
                Err(ProtocolError::Io(std::io::Error::from(
                    std::io::ErrorKind::ConnectionRefused,
                )))
            } else {
                Ok(())
            }
        })
    }
}

#[derive(Default)]
struct CheckedFactory {
    fail: AtomicBool,
    fail_some: AtomicBool,
    hang: AtomicBool,
    built: Mutex<Vec<Arc<CheckedFs>>>,
}

impl BackendFactory for CheckedFactory {
    fn build(&self, spec: &BackendSpec) -> Result<BuiltFs, SourceError> {
        let mut built = self.built.lock().unwrap();
        let fs = Arc::new(CheckedFs {
            fails: self.fail.load(Ordering::SeqCst)
                || (self.fail_some.load(Ordering::SeqCst) && built.len().is_multiple_of(3)),
            hang: AtomicBool::new(self.hang.load(Ordering::SeqCst)),
            finished: AtomicBool::new(false),
        });
        built.push(Arc::clone(&fs));
        Ok(BuiltFs {
            fs,
            real_path: None,
            guard: None,
            encrypted: false,
            canonical_address: spec.address.clone(),
            login_method: Some(LoginMethod::Basic),
        })
    }
}

/// Lets `connect` succeed for a local address without touching the disk.
struct CheckedRoots;

impl crate::LocalRoots for CheckedRoots {
    fn resolve(&self, _address: &str) -> Result<crate::LocalRoot, SourceError> {
        Ok(crate::LocalRoot {
            fs: Arc::new(CheckedFs::default()),
            real_path: None,
            guard: None,
        })
    }
}

struct Fixture {
    db: Arc<VeloxDatabase>,
    factory: Arc<CheckedFactory>,
    manager: Arc<SourceManager>,
    runtime: Arc<SourceRuntime>,
    id: u64,
}

const ADDRESS: &str = "/media";

fn fixture() -> Fixture {
    let db = Arc::new(VeloxDatabase::open(":memory:").unwrap());
    let input = SourceInput {
        kind: SourceKind::Local,
        name: "NAS".into(),
        address: ADDRESS.into(),
        options: String::new(),
        credential_ref: None,
    };
    let id = db
        .create_source_with_library_folders(&input, &[])
        .unwrap()
        .id;
    let factory = Arc::new(CheckedFactory::default());
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        Arc::new(CheckedRoots),
        SourceManagerConfig::default(),
        Arc::new(FakeClock::new(1_700_000_000)),
        factory.clone(),
    );
    let runtime = manager.inner.runtime_entry(id);
    Fixture {
        db,
        factory,
        manager,
        runtime,
        id,
    }
}

/// Stops the first thread that reaches the named point. Returns a receiver
/// signalled on arrival and the sender that lets the thread go.
fn pause_at(
    runtime: &SourceRuntime,
    point: &'static str,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let gate = Mutex::new(Some((arrived_tx, release_rx)));
    *runtime.pause.lock().unwrap() = Some(Arc::new(move |name| {
        if name != point {
            return;
        }
        let taken = gate.lock().unwrap().take();
        if let Some((arrived, release)) = taken {
            let _ = arrived.send(());
            let _ = release.recv();
        }
    }));
    (arrived_rx, release_tx)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

fn status(runtime: &SourceRuntime) -> SourceState {
    runtime.state.lock().unwrap().status.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalidation_keeps_the_result_of_a_check_on_the_new_connection() {
    let _limit = time_limit();
    let f = fixture();
    f.manager.check(f.id, false).await.unwrap();
    let (arrived, release) = pause_at(&f.runtime, "reset");
    let task = tokio::spawn({
        let inner = Arc::clone(&f.manager.inner);
        let runtime = Arc::clone(&f.runtime);
        async move { inner.invalidate_runtime(&runtime, true).await }
    });
    arrived.await.unwrap();
    f.manager.check(f.id, false).await.unwrap();
    release.send(()).unwrap();
    task.await.unwrap();
    assert_eq!(status(&f.runtime), SourceState::Online);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn network_change_keeps_the_result_of_a_check_on_the_new_connection() {
    let _limit = time_limit();
    let f = fixture();
    f.manager.check(f.id, false).await.unwrap();
    let (arrived, release) = pause_at(&f.runtime, "reset");
    let task = std::thread::spawn({
        let inner = Arc::clone(&f.manager.inner);
        let runtime = Arc::clone(&f.runtime);
        move || inner.invalidate_for_network(&runtime)
    });
    arrived.await.unwrap();
    f.manager.check(f.id, false).await.unwrap();
    release.send(()).unwrap();
    task.join().unwrap();
    assert!(matches!(
        f.runtime.state.lock().unwrap().last_check_result,
        Some(Ok(()))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saving_keeps_the_result_of_a_later_failed_check() {
    let _limit = time_limit();
    let f = fixture();
    let source = f.db.get_source(f.id).unwrap().unwrap();
    f.factory.fail.store(true, Ordering::SeqCst);
    let (arrived, release) = pause_at(&f.runtime, "reset");
    let save = tokio::spawn({
        let inner = Arc::clone(&f.manager.inner);
        async move { inner.record_saved_online(source).await }
    });
    arrived.await.unwrap();
    let check = tokio::spawn({
        let manager = Arc::clone(&f.manager);
        let id = f.id;
        async move { manager.check(id, false).await }
    });
    until("the check fails", || {
        status(&f.runtime) == SourceState::Offline
    })
    .await;
    release.send(()).unwrap();
    save.await.unwrap();
    assert!(check.await.unwrap().is_err());
    assert_eq!(status(&f.runtime), SourceState::Offline);
    assert!(!f.db.get_source(f.id).unwrap().unwrap().available);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reactivation_keeps_the_result_of_a_check_on_the_new_connection() {
    let _limit = time_limit();
    let f = fixture();
    f.runtime.removed.store(true, Ordering::SeqCst);
    let (arrived, release) = pause_at(&f.runtime, "reset");
    let task = tokio::spawn({
        let inner = Arc::clone(&f.manager.inner);
        let runtime = Arc::clone(&f.runtime);
        async move { inner.ensure_active(&runtime).await }
    });
    arrived.await.unwrap();
    f.manager.check(f.id, false).await.unwrap();
    release.send(()).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(status(&f.runtime), SourceState::Online);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_does_not_leave_a_source_connecting() {
    let _limit = time_limit();
    let f = fixture();
    f.factory.hang.store(true, Ordering::SeqCst);
    let check = tokio::spawn({
        let manager = Arc::clone(&f.manager);
        let id = f.id;
        async move { manager.check(id, false).await }
    });
    until("connecting", || {
        status(&f.runtime) == SourceState::Connecting
    })
    .await;
    f.manager.remove_source(f.id).await.unwrap();
    assert!(check.await.unwrap().is_err());
    assert_eq!(status(&f.runtime), SourceState::Unknown);
}

struct LastStatus(Mutex<Option<SourceState>>);

impl crate::notify::SourceStatusListener for LastStatus {
    fn on_source_status(&self, info: crate::manager::SourceStatusInfo) {
        *self.0.lock().unwrap() = Some(info.state);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_notification_is_not_delivered_last() {
    let _limit = time_limit();
    let f = fixture();
    let listener = Arc::new(LastStatus(Mutex::new(None)));
    f.manager.set_status_listener(Some(listener.clone()));
    let notify = || {
        let inner = Arc::clone(&f.manager.inner);
        let runtime = Arc::clone(&f.runtime);
        move || inner.notify_runtime(&runtime)
    };
    let (arrived, release) = pause_at(&f.runtime, "notify");
    let older = std::thread::spawn(notify());
    arrived.await.unwrap();
    // While the older notification holds the state lock no newer state can
    // exist yet; otherwise publish one before letting it continue.
    let held = f.runtime.state.try_lock().is_err();
    let newer = std::thread::spawn({
        let runtime = Arc::clone(&f.runtime);
        let notify = notify();
        move || {
            runtime.state.lock().unwrap().status = SourceState::Online;
            notify();
        }
    });
    if held {
        release.send(()).unwrap();
        newer.join().unwrap();
    } else {
        newer.join().unwrap();
        release.send(()).unwrap();
    }
    older.join().unwrap();
    // Delivers what is queued before returning.
    f.manager.set_status_listener(None);
    assert_eq!(*listener.0.lock().unwrap(), Some(SourceState::Online));
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Why the settled state disagrees with the last check, if it does.
fn disagreement(f: &Fixture) -> Option<String> {
    let state = status(&f.runtime);
    if state == SourceState::Connecting {
        return Some("still connecting".into());
    }
    let shared = f.runtime.shared()?;
    let built = f.factory.built.lock().unwrap();
    let fs = built.iter().find(|fs| {
        std::ptr::eq(
            Arc::as_ptr(fs).cast::<u8>(),
            Arc::as_ptr(&shared.fs).cast::<u8>(),
        )
    })?;
    if !fs.finished.load(Ordering::SeqCst) {
        return None;
    }
    let expected = if fs.fails {
        SourceState::Offline
    } else {
        SourceState::Online
    };
    if state != expected {
        return Some(format!(
            "checked {expected:?} on this connection, shows {state:?}"
        ));
    }
    let source = f.db.get_source(f.id).unwrap()?;
    (source.available == fs.fails).then(|| format!("saved available={}", source.available))
}

async fn save_again(manager: Arc<SourceManager>) {
    let draft = crate::Draft {
        kind: SourceKind::Local,
        address: ADDRESS.into(),
        username: None,
        password: None,
        domain: None,
        trusted_cert_fingerprints: Vec::new(),
    };
    let connection = manager.connect(draft).await.unwrap();
    // Fails when two saves race for the same address.
    let _ = connection.save("NAS", false, &[]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_interleavings_settle_on_the_last_check() {
    let _limit = time_limit();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for round in 0..150 {
        let f = Arc::new(fixture());
        f.factory.fail_some.store(round % 2 == 1, Ordering::SeqCst);
        // Holds some resets and notifications a little, to widen the windows
        // another operation can slip into.
        let pauses = AtomicUsize::new(round);
        *f.runtime.pause.lock().unwrap() = Some(Arc::new(move |_| {
            let micros = [0, 0, 200, 1000][pauses.fetch_add(7, Ordering::SeqCst) % 4];
            std::thread::sleep(Duration::from_micros(micros));
        }));
        let mut tasks = Vec::new();
        let mut ran = Vec::new();
        for _ in 0..12 {
            let op = rng.below(8);
            let delay = rng.below(20);
            ran.push(op);
            let f = Arc::clone(&f);
            tasks.push(tokio::spawn(async move {
                for _ in 0..delay {
                    tokio::task::yield_now().await;
                }
                let manager = Arc::clone(&f.manager);
                match op {
                    0..=2 => {
                        let _ = manager.check(f.id, op == 0).await;
                    }
                    3 => {
                        let _ = manager.trust_certificate(f.id, &"aa".repeat(32)).await;
                    }
                    4 => {
                        let update = crate::ConnectionUpdate {
                            username: Some("user".into()),
                            password: Some(crate::Secret::new(format!("p{delay}"))),
                            ..Default::default()
                        };
                        let _ = manager.update_connection(f.id, update).await;
                    }
                    5 => manager.inner.invalidate_for_network(&f.runtime),
                    6 => {
                        let _ = manager.remove_source(f.id).await;
                        save_again(manager).await;
                    }
                    _ => save_again(manager).await,
                }
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        // A check that lost its callers may still be finishing.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while let Some(problem) = disagreement(&f) {
            assert!(
                std::time::Instant::now() < deadline,
                "round {round}, operations {ran:?}: {problem}"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}
