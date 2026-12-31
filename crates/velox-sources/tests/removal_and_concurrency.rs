mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use bytes::Bytes;
use common::webdav::*;
use common::*;
use velox_model::library::{Source, SourceKind};
use velox_protocol::source::BoxFuture;
use velox_protocol::{DirEntries, DirEntry, FileSystem, MediaSource, ProtocolError};
use velox_sources::*;
use velox_storage::VeloxDatabase;

fn manager_with(
    fs: Arc<FakeFs>,
    clock: &FakeClock,
    secrets: Arc<dyn SecretStore>,
    config: SourceManagerConfig,
) -> (Arc<SourceManager>, Arc<VeloxDatabase>, Arc<TestFactory>) {
    let db = memory_db();
    let factory = TestFactory::new();
    factory.set_default(fs);
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        secrets,
        PathLocalRoots::boxed(),
        config,
        Arc::new(clock.clone()),
        factory.clone(),
    );
    (manager, db, factory)
}

fn add_smb(db: &VeloxDatabase, name: &str) -> u64 {
    add_source(
        db,
        SourceKind::Smb,
        name,
        &format!("smb://{name}.example/share"),
        "",
        None,
        &[],
    )
    .id
}

#[tokio::test]
async fn blocked_source_never_logs_in_again_across_24h_operations_network_and_foreground() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 4, None)]);
    fs.set_small_file("a.mkv", b"data");
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_smb(&db, "nas");
    let managed = manager.file_system(id);
    let mut listing = managed.list("").await.unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());
    let media = manager.open_media(id, "a.mkv").await.unwrap();
    assert_eq!(&media.read_at(0, 4).await.unwrap()[..], b"data");

    fs.set_check_error(Some(FakeError::Unauthorized));
    assert_eq!(
        manager.reconnect(id).await.unwrap_err(),
        SourceError::WrongPassword
    );
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::WrongPassword
    );
    let baseline_checks = fs.check_count();
    let baseline_lists = fs.list_count();
    let baseline_opens = fs.open_count();

    let check_blocked = || async {
        assert!(matches!(
            managed.list("").await.err().unwrap(),
            ProtocolError::Unauthorized
        ));
        assert!(matches!(
            managed.stat("a.mkv").await.err().unwrap(),
            ProtocolError::Unauthorized
        ));
        assert!(matches!(
            managed.open("a.mkv").await.err().unwrap(),
            ProtocolError::Unauthorized
        ));
        assert!(matches!(
            managed.read_small("a.mkv", 16).await.err().unwrap(),
            ProtocolError::Unauthorized
        ));
        assert!(managed.directory_identity("").await.is_none());
        assert_eq!(
            manager.open_media(id, "a.mkv").await.err().unwrap(),
            SourceError::WrongPassword
        );
        // Already-open playback may continue on its existing connection.
        assert_eq!(&media.read_at(0, 4).await.unwrap()[..], b"data");
    };

    check_blocked().await;
    assert_eq!(fs.list_count(), baseline_lists);
    assert_eq!(fs.open_count(), baseline_opens);
    assert_eq!(fs.check_count(), baseline_checks);

    // Before ten minutes only network changes and foreground transitions happen.
    for _ in 0..5 {
        manager.on_network_changed();
        sleeping(&clock, Duration::from_secs(1)).await;
        clock.advance_secs(1);
        settle().await;
        check_blocked().await;
    }
    manager.set_foreground(false);
    clock.advance_secs(60);
    manager.set_foreground(true);
    settle().await;
    assert_eq!(fs.check_count(), baseline_checks);

    // Ten minute retry: exactly one real login attempt.
    while clock.now_epoch_sec() < 1_700_000_600 {
        clock.advance_secs(1);
        tokio::task::yield_now().await;
    }
    wait_until("fs.check_count() == baseline_checks + 1", || {
        fs.check_count() == baseline_checks + 1
    })
    .await;
    settle().await;
    assert_eq!(fs.check_count(), baseline_checks + 1);

    // More operations, network changes, and foreground transitions; no login.
    for _ in 0..5 {
        check_blocked().await;
        manager.on_network_changed();
        clock.advance_secs(1);
        manager.set_foreground(false);
        manager.set_foreground(true);
        settle().await;
    }
    assert_eq!(fs.check_count(), baseline_checks + 1);

    // Sixty minute retry: exactly one more real login attempt.
    while clock.now_epoch_sec() < 1_700_003_600 {
        clock.advance_secs(1);
        tokio::task::yield_now().await;
    }
    wait_until("fs.check_count() == baseline_checks + 2", || {
        fs.check_count() == baseline_checks + 2
    })
    .await;

    // Rest of the 24 hours: no further login attempts.
    let start = clock.now_epoch_sec();
    for hour in 0..23 {
        for _ in 0..2 {
            check_blocked().await;
            manager.on_network_changed();
            clock.advance_secs(1);
        }
        manager.set_foreground(false);
        clock.advance_secs(301);
        manager.set_foreground(true);
        let target = start + (hour + 1) * 3600;
        while clock.now_epoch_sec() < target {
            // Absence check: no login is expected in this hour.
            clock.advance_secs(1);
            tokio::task::yield_now().await;
        }
        for _ in 0..30 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            fs.check_count(),
            baseline_checks + 2,
            "unexpected login attempt during hour {hour}"
        );
    }
    assert_eq!(fs.check_count(), baseline_checks + 2);
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::WrongPassword
    );
}

#[tokio::test]
async fn root_named_as_library_category_recognizes_season_subfolders_within_list_budget() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    let season_names = ["Season 1", "第一季", "S01", "特别篇", "Specials", "S1"];
    for index in 0..200 {
        let show = format!("Show{index:03}");
        fs.add_dir("", &show);
        let season = season_names[index % season_names.len()];
        fs.add_dir(&show, season);
    }
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_source(
        &db,
        SourceKind::Webdav,
        "NAS",
        "https://nas.example/library/",
        "",
        None,
        &[],
    )
    .id;
    let suggestions = manager.suggest_folders(id).await.unwrap();
    assert_eq!(suggestions.items.len(), 1, "{suggestions:?}");
    let root = &suggestions.items[0];
    assert!(root.is_root);
    assert!(root.selected);
    assert_eq!(root.path, "");
    assert_eq!(root.kind, Some(velox_model::library::FolderKind::Auto));
    assert!(fs.list_count() <= 40);

    // A child that is itself a season folder still counts.
    let clock2 = FakeClock::new(1_700_000_000);
    let fs2 = FakeFs::new(Some(Arc::new(clock2.clone())));
    fs2.add_dir("", "第一季");
    let (manager2, db2, _) = manager_with(
        fs2.clone(),
        &clock2,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id2 = add_source(
        &db2,
        SourceKind::Webdav,
        "NAS2",
        "https://nas2.example/season/",
        "",
        None,
        &[],
    )
    .id;
    let suggestions2 = manager2.suggest_folders(id2).await.unwrap();
    assert_eq!(suggestions2.items.len(), 1, "{suggestions2:?}");
    assert!(suggestions2.items[0].is_root);
    assert!(suggestions2.items[0].selected);
}

#[tokio::test]
async fn second_remove_keeps_removed_and_interrupts_old_operations() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_smb(&db, "nas");
    let managed = manager.file_system(id);
    let mut listing = managed.list("").await.unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());
    manager.remove_source(id).await.unwrap();
    assert_eq!(
        manager.remove_source(id).await.unwrap_err(),
        SourceError::NotFound
    );
    let err = managed.list("").await.err().unwrap();
    assert!(matches!(err, ProtocolError::Interrupted(_)), "{err:?}");
}

struct RecordingListener {
    events: Mutex<Vec<SourceStatusInfo>>,
}

impl SourceStatusListener for RecordingListener {
    fn on_source_status(&self, status: SourceStatusInfo) {
        self.events.lock().unwrap().push(status);
    }
}

#[tokio::test]
async fn readded_source_is_online_notified_and_has_connection_time() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let dir = TempDir::new("readd-local");
    let db = memory_db();
    let manager = SourceManager::new(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
    );
    let listener = Arc::new(RecordingListener {
        events: Mutex::new(Vec::new()),
    });
    manager.set_status_listener(Some(listener.clone()));
    let path = dir.path.to_string_lossy().to_string();
    let saved = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap()
        .save("Local", false, &[])
        .await
        .unwrap();
    let id = saved.id;
    std::fs::remove_dir_all(&dir.path).unwrap();
    let _ = manager.check(id, false).await;
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Offline
    );
    manager.remove_source(id).await.unwrap();
    std::fs::create_dir_all(&dir.path).unwrap();
    listener.events.lock().unwrap().clear();
    let again = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap()
        .save("Again", false, &[])
        .await
        .unwrap();
    assert_eq!(again.id, id);
    let status = manager.source_status(id).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::Online);
    assert!(status.last_connected_at_epoch_sec.is_some());
    let deadline = Instant::now() + WAIT;
    loop {
        if listener
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.source_id == id && event.state == SourceState::Online)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no Online notification delivered"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn network_change_cancelled_by_background_is_replayed_on_foreground() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs1 = FakeFs::new(Some(Arc::new(clock.clone())));
    fs1.set_dir("", vec![make_file("old.mkv", "old.mkv", 1, None)]);
    let fs2 = FakeFs::new(Some(Arc::new(clock.clone())));
    fs2.set_dir("", vec![make_file("new.mkv", "new.mkv", 1, None)]);
    let db = memory_db();
    let factory = TestFactory::new();
    let address = "https://nas.example/dav/";
    factory.set(address, fs1.clone());
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
        factory.clone(),
    );
    let id = add_source(&db, SourceKind::Webdav, "NAS", address, "", None, &[]).id;
    let _ = manager.file_system(id).list("").await.unwrap();
    factory.set(address, fs2.clone());
    manager.on_network_changed();
    sleeping(&clock, Duration::from_secs(1)).await;
    clock.advance(Duration::from_millis(500));
    manager.set_foreground(false);
    settle().await;
    clock.advance_secs(2);
    // The delayed network change runs and is put off while in background.
    nothing_sleeping(&clock).await;
    settle().await;
    assert_eq!(fs2.check_count(), 0);
    manager.set_foreground(true);
    sleeping(&clock, Duration::from_secs(1)).await;
    clock.advance_secs(1);
    wait_until("fs2.check_count() >= 1", || fs2.check_count() >= 1).await;
    let deadline = Instant::now() + WAIT;
    loop {
        if manager
            .source_status(id)
            .await
            .ok()
            .flatten()
            .is_some_and(|status| status.state == SourceState::Online)
        {
            break;
        }
        assert!(Instant::now() < deadline, "status did not become online");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
}

struct PanickingListFs;

impl FileSystem for PanickingListFs {
    fn list<'a>(&'a self, _path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move { panic!("producer terminated unexpectedly") })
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
        _max: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move { Err(ProtocolError::Unsupported("read".into())) })
    }
    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move { Ok(()) })
    }
}

struct FixedFsFactory(Arc<dyn FileSystem>);

impl BackendFactory for FixedFsFactory {
    fn build(&self, spec: &BackendSpec) -> Result<BuiltFs, SourceError> {
        Ok(BuiltFs {
            fs: Arc::clone(&self.0),
            real_path: None,
            guard: None,
            encrypted: false,
            canonical_address: spec.address.clone(),
            login_method: Some(LoginMethod::Local),
        })
    }
}

#[tokio::test]
async fn browse_reports_producer_channel_close_as_error_without_cache_write() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let cache_dir = TempDir::new("producer-close-cache");
    let db = memory_db();
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
        Arc::new(clock),
        Arc::new(FixedFsFactory(Arc::new(PanickingListFs))),
    );
    let id = add_source(
        &db,
        SourceKind::Webdav,
        "NAS",
        "https://nas.example/dav/",
        "",
        None,
        &[],
    )
    .id;
    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    let item = tokio::time::timeout(WAIT, cursor.next())
        .await
        .expect("cursor hung")
        .expect("cursor ended without error");
    assert!(item.is_err(), "expected error, got {item:?}");
    // Checks that no cache file appears for the failed listing.
    settle().await;
    let leftovers: usize = std::fs::read_dir(&cache_dir.path)
        .map(|rd| {
            rd.flatten()
                .map(|entry| {
                    if entry.path().is_dir() {
                        std::fs::read_dir(entry.path())
                            .map(|inner| inner.count())
                            .unwrap_or(0)
                    } else {
                        1
                    }
                })
                .sum()
        })
        .unwrap_or(0);
    assert_eq!(leftovers, 0, "cache wrote after producer ended abnormally");
}

#[tokio::test]
async fn pending_cache_write_is_dropped_after_source_removal() {
    let _limit = time_limit();
    let root = TempDir::new("stale-cache-write");
    let cache = DirectoryCache::new(&root.path);
    let entries = vec![make_file("old.mkv", "old.mkv", 1, None)];
    let guard = cache.begin_write(42, "");
    cache.remove_source(42).await.unwrap();
    cache
        .store_raw_guarded(guard, 42, "", &entries, false, 1_700_000_000)
        .await
        .unwrap();
    let leftovers: usize = std::fs::read_dir(&root.path)
        .map(|rd| {
            rd.flatten()
                .map(|entry| {
                    if entry.path().is_dir() {
                        std::fs::read_dir(entry.path())
                            .map(|inner| inner.count())
                            .unwrap_or(0)
                    } else {
                        1
                    }
                })
                .sum()
        })
        .unwrap_or(0);
    assert_eq!(leftovers, 0, "stale guard wrote cache after removal");
}

#[tokio::test]
async fn browse_in_flight_after_source_removal_does_not_write_cache() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let cache_dir = TempDir::new("remove-inflight-cache");
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    fs.set_list_delay("", Duration::from_secs(2));
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
    );
    let id = add_source(
        &db,
        SourceKind::Webdav,
        "NAS",
        "https://nas.example/dav/",
        "",
        None,
        &[],
    )
    .id;
    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    wait_until("fs.list_count() >= 1", || fs.list_count() >= 1).await;
    manager.remove_source(id).await.unwrap();
    clock.advance_secs(2);
    let drain_deadline = Instant::now() + WAIT;
    loop {
        let next = tokio::time::timeout(Duration::from_millis(200), cursor.next()).await;
        match next {
            Ok(Some(Ok(snapshot))) if snapshot.complete => break,
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(_))) | Ok(None) => break,
            Err(_) => {
                assert!(
                    Instant::now() < drain_deadline,
                    "cursor stuck after removal"
                );
            }
        }
    }
    drop(cursor);
    let deadline = Instant::now() + WAIT;
    loop {
        let leftovers: usize = std::fs::read_dir(&cache_dir.path)
            .map(|rd| {
                rd.flatten()
                    .map(|entry| {
                        if entry.path().is_dir() {
                            std::fs::read_dir(entry.path())
                                .map(|inner| inner.count())
                                .unwrap_or(0)
                        } else {
                            1
                        }
                    })
                    .sum()
            })
            .unwrap_or(0);
        if leftovers > 0 {
            panic!("cache left {leftovers} file(s) after source removal");
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

struct CaptureBlockStore {
    inner: Arc<MemorySecretStore>,
    armed: AtomicBool,
    started: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl CaptureBlockStore {
    fn new(
        started: std::sync::mpsc::SyncSender<()>,
        release: std::sync::mpsc::Receiver<()>,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: MemorySecretStore::new(),
            armed: AtomicBool::new(false),
            started: Mutex::new(Some(started)),
            release: Mutex::new(Some(release)),
        })
    }
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }
    fn get(&self, reference: &str) -> Option<String> {
        self.inner.get(reference)
    }
}

impl SecretStore for CaptureBlockStore {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError> {
        let loaded = self.inner.load(reference)?;
        if self.armed.swap(false, Ordering::SeqCst) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
        Ok(loaded)
    }
    fn save(&self, reference: &str, secret: &Secret) -> Result<(), SecretStoreError> {
        self.inner.save(reference, secret)
    }
    fn delete(&self, reference: &str) -> Result<(), SecretStoreError> {
        self.inner.delete(reference)
    }
    fn list(&self) -> Result<Vec<String>, SecretStoreError> {
        self.inner.list()
    }
}

fn auth_handler(allowed_bob_new: bool) -> (Handler, Arc<AtomicBool>) {
    let saw_bob_new = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&saw_bob_new);
    let handler: Handler = Arc::new(move |request: RawRequest| {
        let pair = request
            .header("authorization")
            .and_then(|value| value.strip_prefix("Basic "))
            .and_then(|encoded| {
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .ok()
            })
            .and_then(|bytes| String::from_utf8(bytes).ok());
        if pair.as_deref() == Some("bob:new") {
            saw.store(true, Ordering::SeqCst);
        }
        let allowed = match pair.as_deref() {
            Some("alice:old") | Some("alice:new") | Some("bob:old") => true,
            Some("bob:new") => allowed_bob_new,
            _ => false,
        };
        if !allowed {
            return TestResponse::Response {
                status: 401,
                headers: vec![("WWW-Authenticate".into(), "Basic realm=\"test\"".into())],
                body: Vec::new(),
            };
        }
        if request.method == "PROPFIND" {
            return TestResponse::status(
                207,
                r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
            );
        }
        TestResponse::empty(405)
    });
    (handler, saw_bob_new)
}

async fn run_concurrent_update_case(
    allowed_bob_new: bool,
) -> (
    Result<Source, SourceError>,
    Option<Source>,
    bool,
    Arc<CaptureBlockStore>,
) {
    let clock = FakeClock::new(1_700_000_000);
    let (handler, saw_bob_new) = auth_handler(allowed_bob_new);
    let server = start_plain(handler).await;
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
    let store = CaptureBlockStore::new(started_tx, release_rx);
    let db = memory_db();
    let manager = SourceManager::new(
        Arc::clone(&db),
        store.clone(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
    );
    let address = format!("http://{}/dav", server.addr);
    let source = manager
        .connect(
            Draft::new(SourceKind::Webdav, &address)
                .with_username("alice")
                .with_password("old"),
        )
        .await
        .unwrap()
        .save("NAS", false, &[])
        .await
        .unwrap();
    let id = source.id;
    store.arm();
    let update_a = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move {
            manager
                .update_connection(
                    id,
                    ConnectionUpdate {
                        username: Some("bob".into()),
                        ..Default::default()
                    },
                )
                .await
        }
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    let update_b = manager
        .update_connection(
            id,
            ConnectionUpdate {
                password: Some(Secret::new("new")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(update_b.credential_ref.is_some());
    release_tx.send(()).unwrap();
    let result_a = update_a.await.unwrap();
    let current = db.get_source(id).unwrap().unwrap();
    (
        result_a,
        Some(current),
        saw_bob_new.load(Ordering::SeqCst),
        store,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_connection_updates_revalidate_before_commit() {
    let _limit = time_limit();
    let (result, current, saw_bob_new, store) = run_concurrent_update_case(true).await;
    let current = current.unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert!(saw_bob_new, "second validation never used bob/new");
    assert_eq!(
        SourceOptions::from_json_str(&current.options)
            .username
            .as_deref(),
        Some("bob")
    );
    assert_eq!(
        current
            .credential_ref
            .as_ref()
            .and_then(|reference| store.get(reference))
            .as_deref(),
        Some("new")
    );

    let (result, current, _saw, store) = run_concurrent_update_case(false).await;
    let current = current.unwrap();
    assert_eq!(result.err(), Some(SourceError::WrongPassword));
    assert_eq!(
        SourceOptions::from_json_str(&current.options)
            .username
            .as_deref(),
        Some("alice"),
        "stale username committed after revalidation failed"
    );
    assert_eq!(
        current
            .credential_ref
            .as_ref()
            .and_then(|reference| store.get(reference))
            .as_deref(),
        Some("new")
    );
}

#[tokio::test]
async fn a_file_opened_through_the_manager_passes_the_link_through() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 4, None)]);
    let (manager, db, _) = manager_with(
        fs,
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_smb(&db, "nas");
    let media = manager.open_media(id, "a.mkv").await.unwrap();

    assert_eq!(media.max_parallel_reads(), 3);
    assert!(media.is_unreachable());
    let told = NETWORK_CHANGES.load(Ordering::SeqCst);
    media.network_changed();
    assert_eq!(NETWORK_CHANGES.load(Ordering::SeqCst), told + 1);
    assert_eq!(media.reconnects(), (7, Duration::from_millis(9)));
    assert_eq!(media.silence_limit(), Some(Duration::from_secs(33)));
}
