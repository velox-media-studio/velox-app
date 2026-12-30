mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use velox_model::library::SourceKind;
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

fn add_fake_source(db: &VeloxDatabase, name: &str, options: &str) -> u64 {
    let address = format!("https://{name}.example/dav/");
    add_source(db, SourceKind::Webdav, name, &address, options, None, &[]).id
}

#[tokio::test]
async fn file_system_gate_blocks_wrong_password_coalesces_and_feeds_read_at() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let (manager, db, factory) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_fake_source(&db, "nas", "");
    let managed = manager.file_system(id);

    // Concurrent unknown operations share one check.
    fs.set_check_delay(Some(Duration::from_secs(1)));
    let mut handles = Vec::new();
    for _ in 0..16 {
        let managed = Arc::clone(&managed);
        handles.push(tokio::spawn(async move { managed.list("").await.is_ok() }));
    }
    wait_until("fs.check_started() == 1", || fs.check_started() == 1).await;
    sleeping(&clock, Duration::from_secs(1)).await;
    clock.advance_secs(1);
    for handle in handles {
        assert!(handle.await.unwrap());
    }
    assert_eq!(fs.check_count(), 1);
    fs.set_check_delay(None);

    // A rejected password blocks immediately without dialing again.
    let fs2 = FakeFs::new(Some(Arc::new(clock.clone())));
    fs2.set_check_error(Some(FakeError::Unauthorized));
    let (manager2, db2, _) = manager_with(
        fs2.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id2 = add_fake_source(&db2, "nas2", "");
    let managed2 = manager2.file_system(id2);
    assert!(matches!(
        managed2.list("").await,
        Err(velox_protocol::ProtocolError::Unauthorized)
    ));
    assert_eq!(fs2.check_count(), 1);
    let _ = managed2.stat("a.mkv").await;
    assert_eq!(fs2.check_count(), 1);
    assert_eq!(
        manager2.source_status(id2).await.unwrap().unwrap().state,
        SourceState::WrongPassword
    );

    // Online hot path: no database writes, no notifications, no extra checks.
    fs2.set_check_error(None);
    manager2.reconnect(id2).await.unwrap();
    let revisions = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&revisions);
    db2.set_revision_listener(Some(Arc::new(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    })));
    let build_before = factory.build_count.load(Ordering::SeqCst);
    for _ in 0..100 {
        let mut listing = managed2.list("").await.unwrap();
        let _ = listing.next_batch().await;
    }
    assert_eq!(revisions.load(Ordering::SeqCst), 0);
    assert_eq!(factory.build_count.load(Ordering::SeqCst), build_before);
    assert_eq!(fs2.check_count(), 2);

    // read_at success and failure feed status.
    fs2.set_small_file("movie.mkv", b"payload");
    let media = manager2.open_media(id2, "movie.mkv").await.unwrap();
    assert_eq!(&media.read_at(0, 7).await.unwrap()[..], b"payload");
    fs2.set_media_read_error("movie.mkv", Some(FakeError::Unreachable));
    let media_bad = manager2.open_media(id2, "movie.mkv").await.unwrap();
    fs2.set_check_error(Some(FakeError::Unreachable));
    clock.advance_secs(3);
    let err = media_bad.read_at(0, 7).await.unwrap_err();
    assert!(matches!(err, velox_protocol::ProtocolError::Unreachable(_)));
    // read_at returns before the background status check finishes.
    // Returns once the background status check has fully finished.
    assert!(manager2.check(id2, false).await.is_err());
    assert_eq!(
        manager2.source_status(id2).await.unwrap().unwrap().state,
        SourceState::Offline
    );
    assert_eq!(fs2.check_count(), 3);
    fs2.set_media_read_error("movie.mkv", None);
    fs2.set_check_error(None);
    // A fresh offline failure is reused for two seconds; wait past it.
    clock.advance_secs(3);
    let media_ok = manager2.open_media(id2, "movie.mkv").await.unwrap();
    assert_eq!(&media_ok.read_at(0, 7).await.unwrap()[..], b"payload");
    assert_eq!(
        manager2.source_status(id2).await.unwrap().unwrap().state,
        SourceState::Online
    );
}

#[tokio::test]
async fn old_generation_results_do_not_pollute_new_connection() {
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
    fs1.set_media_read_error("movie.mkv", Some(FakeError::Unreachable));
    let old_media = manager.open_media(id, "movie.mkv").await.unwrap();

    // Change the connection, then make the new one online.
    factory.set(address, fs2.clone());
    manager
        .trust_certificate(id, &"aa".repeat(32))
        .await
        .unwrap();
    let _ = manager.file_system(id).list("").await.unwrap();
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );

    // A failure on the old connection must not mark the new one offline and
    // its success must not resurrect/alter the new connection.
    let _ = old_media.read_at(0, 4).await.unwrap_err();
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
    assert_eq!(fs2.check_count(), 1);
}

#[tokio::test]
async fn cancelled_check_caller_does_not_wedge_flight() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    fs.set_check_delay(Some(Duration::from_secs(10)));
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_fake_source(&db, "nas", "");

    let first = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.check(id, false).await }
    });
    wait_until("fs.check_started() == 1", || fs.check_started() == 1).await;
    first.abort();
    let _ = first.await;

    let second = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.check(id, false).await }
    });
    // Lets the second caller join the flight. Arriving late is also fine:
    // it then sees the finished result.
    settle().await;
    sleeping(&clock, Duration::from_secs(10)).await;
    clock.advance_secs(10);
    let result = tokio::time::timeout(WAIT, second)
        .await
        .expect("second check stuck")
        .unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(fs.check_count(), 1);

    // Normal operations complete promptly after cancellations.
    let result = tokio::time::timeout(WAIT, manager.file_system(id).list(""))
        .await
        .expect("operation stuck");
    assert!(result.is_ok());
}

#[tokio::test]
async fn not_found_subpath_and_file_keep_source_online() {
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
    let id = add_fake_source(&db, "nas", "");
    let _ = manager.file_system(id).list("").await.unwrap();

    fs.set_open_error("deleted.mkv", FakeError::NotFound);
    let err = match manager.open_media(id, "deleted.mkv").await {
        Ok(_) => panic!("expected error"),
        Err(error) => error,
    };
    assert_eq!(err, SourceError::NotFound);
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );

    fs.set_list_error("gone", FakeError::NotFound);
    let mut cursor = manager
        .open_folder(id, "gone", FolderQuery::default())
        .await
        .unwrap();
    assert_eq!(
        cursor.next().await.unwrap().unwrap_err(),
        SourceError::NotFound
    );
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );

    // Only a missing root marks the source NotFound.
    fs.set_list_error("", FakeError::NotFound);
    fs.set_check_error(Some(FakeError::NotFound));
    clock.advance_secs(3);
    let _ = manager.reconnect(id).await;
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::NotFound
    );
}

#[tokio::test]
async fn auto_retry_advances_strictly_when_server_is_unreachable() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![]);
    fs.set_check_error(Some(FakeError::Unauthorized));
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_fake_source(&db, "nas", "");
    assert_eq!(
        manager.check(id, false).await.unwrap_err(),
        SourceError::WrongPassword
    );
    assert_eq!(fs.check_count(), 1);

    fs.set_check_error(Some(FakeError::Unreachable));
    sleeping(&clock, Duration::from_secs(600)).await;
    clock.advance_secs(601);
    wait_until("fs.check_count() == 2", || fs.check_count() == 2).await;
    // With the fake clock frozen no further attempts may fire immediately.
    // The next retry is scheduled, not fired: the clock has not moved.
    sleeping(&clock, Duration::from_secs(600)).await;
    assert_eq!(fs.check_count(), 2);
}

#[tokio::test]
async fn open_folder_returns_cursor_immediately_and_serves_cache_after_300ms() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let cache_dir = TempDir::new("rework-open-cache");
    let fs1 = FakeFs::new(Some(Arc::new(clock.clone())));
    fs1.set_dir("", vec![make_file("old.mkv", "old.mkv", 1, None)]);
    let db = memory_db();
    let factory1 = TestFactory::new();
    factory1.set_default(fs1.clone());
    let manager1 = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
        Arc::new(clock.clone()),
        factory1,
    );
    let id = add_fake_source(&db, "nas", "");
    let mut cursor = manager1
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    assert!(cursor.next().await.unwrap().unwrap().complete);
    drop(cursor);
    wait_until("the listing cache file", || has_cache_file(&cache_dir.path)).await;

    // New manager, server check hangs. open_folder returns immediately and
    // stale cached content arrives at 300ms.
    let clock2 = FakeClock::new(1_700_000_000);
    let fs2 = FakeFs::new(Some(Arc::new(clock2.clone())));
    fs2.set_dir("", vec![make_file("new.mkv", "new.mkv", 1, None)]);
    fs2.set_check_delay(Some(Duration::from_secs(10)));
    let factory2 = TestFactory::new();
    factory2.set_default(fs2.clone());
    let manager2 = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
        Arc::new(clock2.clone()),
        factory2,
    );
    // The server check hangs on the frozen fake clock, so returning at all
    // proves that open_folder does not wait for it.
    let mut cursor =
        tokio::time::timeout(WAIT, manager2.open_folder(id, "", FolderQuery::default()))
            .await
            .expect("open_folder waited for the server")
            .unwrap();
    sleeping(&clock2, Duration::from_millis(300)).await;
    clock2.advance(Duration::from_millis(300));
    let stale = tokio::time::timeout(WAIT, cursor.next())
        .await
        .expect("stale snapshot not delivered")
        .unwrap()
        .unwrap();
    assert!(stale.stale);
    assert_eq!(stale.entries[0].name, "old.mkv");
    drop(cursor);

    // Known wrong password still fails directly from open_folder.
    let clock3 = FakeClock::new(1_700_000_000);
    let fs3 = FakeFs::new(Some(Arc::new(clock3.clone())));
    fs3.set_check_error(Some(FakeError::Unauthorized));
    let factory3 = TestFactory::new();
    factory3.set_default(fs3.clone());
    let manager3 = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
        Arc::new(clock3.clone()),
        factory3,
    );
    assert_eq!(
        manager3.check(id, false).await.unwrap_err(),
        SourceError::WrongPassword
    );
    let err = manager3
        .open_folder(id, "", FolderQuery::default())
        .await
        .err()
        .unwrap();
    assert_eq!(err, SourceError::WrongPassword);
    assert_eq!(fs3.list_count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plain_thread_construction_runs_scheduler_and_network_change() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let db = memory_db();
    let factory = TestFactory::new();
    factory.set_default(fs.clone());
    let id = add_fake_source(&db, "nas", "");

    let db_for_thread = Arc::clone(&db);
    let factory_for_thread = Arc::clone(&factory);
    let clock_for_thread = Arc::new(clock.clone());
    let manager = std::thread::spawn(move || {
        SourceManager::with_factory(
            db_for_thread,
            MemorySecretStore::new(),
            PathLocalRoots::boxed(),
            SourceManagerConfig::default(),
            clock_for_thread,
            factory_for_thread,
        )
    })
    .join()
    .unwrap();

    assert!(manager.check(id, false).await.is_ok());
    assert_eq!(fs.check_count(), 1);

    // on_network_changed called from a thread without a Tokio context.
    fs.set_check_error(Some(FakeError::Unreachable));
    assert_eq!(
        manager.check(id, true).await.unwrap_err(),
        SourceError::Offline
    );
    let before_retry = fs.check_count();
    sleeping(&clock, Duration::from_secs(5)).await;
    clock.advance_secs(5);
    wait_until("fs.check_count() == before_retry + 1", || {
        fs.check_count() == before_retry + 1
    })
    .await;

    fs.set_check_error(None);
    sleeping(&clock, Duration::from_secs(15)).await;
    clock.advance_secs(1);
    let manager_for_thread = Arc::clone(&manager);
    std::thread::spawn(move || manager_for_thread.on_network_changed())
        .join()
        .unwrap();
    let before_network = fs.check_count();
    sleeping(&clock, Duration::from_secs(1)).await;
    clock.advance_secs(1);
    wait_until("fs.check_count() > before_network", || {
        fs.check_count() > before_network
    })
    .await;
    drop(manager);
}

#[tokio::test]
async fn missing_keychain_secret_is_wrong_password_without_network() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    let db = memory_db();
    let factory = TestFactory::new();
    factory.set_default(fs.clone());
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
        factory.clone(),
    );
    let id = add_source(
        &db,
        SourceKind::Webdav,
        "NAS",
        "https://nas.example/dav/",
        r#"{"username":"alice"}"#,
        Some("velox.source.missing"),
        &[],
    )
    .id;
    assert_eq!(
        manager.check(id, false).await.unwrap_err(),
        SourceError::WrongPassword
    );
    assert_eq!(fs.check_count(), 0);
    assert_eq!(factory.build_count.load(Ordering::SeqCst), 0);
    let err = manager.open_media(id, "movie.mkv").await.err().unwrap();
    assert_eq!(err, SourceError::WrongPassword);
    assert_eq!(fs.open_count(), 0);
}

struct FlakyLocalRoots {
    fail: Mutex<bool>,
    path: Mutex<PathBuf>,
    resolves: AtomicUsize,
    released: AtomicUsize,
}

impl LocalRoots for FlakyLocalRoots {
    fn resolve(&self, address: &str) -> Result<LocalRoot, SourceError> {
        if address != "content://tree/root" {
            return Err(SourceError::InvalidAddress {
                code: AddressErrorCode::UnsupportedKind,
            });
        }
        self.resolves.fetch_add(1, Ordering::SeqCst);
        if *self.fail.lock().unwrap() {
            return Err(SourceError::Offline);
        }
        let path = self.path.lock().unwrap().clone();
        let counter = self as *const FlakyLocalRoots as usize;
        Ok(LocalRoot {
            fs: Arc::new(velox_protocol::LocalFileSystem::new(&path)),
            real_path: Some(path),
            guard: Some(LocalRootGuard::new(move || {
                // SAFETY: the roots outlive the manager in this test.
                let roots = unsafe { &*(counter as *const FlakyLocalRoots) };
                roots.released.fetch_add(1, Ordering::SeqCst);
            })),
        })
    }
}

#[tokio::test]
async fn local_resolve_failure_is_offline_retried_and_guard_released_once() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let dir_a = TempDir::new("local-a");
    let dir_b = TempDir::new("local-b");
    std::fs::write(dir_a.path.join("a.mkv"), b"a").unwrap();
    std::fs::write(dir_b.path.join("b.mkv"), b"b").unwrap();
    let roots = Arc::new(FlakyLocalRoots {
        fail: Mutex::new(false),
        path: Mutex::new(dir_a.path.clone()),
        resolves: AtomicUsize::new(0),
        released: AtomicUsize::new(0),
    });
    let db = memory_db();
    let manager = SourceManager::new(
        Arc::clone(&db),
        MemorySecretStore::new(),
        roots.clone(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
    );
    let id = add_source(
        &db,
        SourceKind::Local,
        "Local",
        "content://tree/root",
        "",
        None,
        &[],
    )
    .id;
    let mut listing = manager.file_system(id).list("").await.unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());
    assert_eq!(roots.resolves.load(Ordering::SeqCst), 1);

    // Disk disappears: the check fails with NotFound and drops the old guard.
    std::fs::remove_dir_all(&dir_a.path).unwrap();
    let _ = manager.reconnect(id).await;
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Offline
    );
    assert_eq!(roots.released.load(Ordering::SeqCst), 1);

    // Retry fails while the resolver still errors, with offline backoff.
    *roots.fail.lock().unwrap() = true;
    sleeping(&clock, Duration::from_secs(5)).await;
    clock.advance_secs(5);
    wait_until("roots.resolves.load(Ordering::SeqCst) == 2", || {
        roots.resolves.load(Ordering::SeqCst) == 2
    })
    .await;
    // The next retry is scheduled, so no other one is in progress.
    sleeping(&clock, Duration::from_secs(15)).await;
    assert_eq!(roots.resolves.load(Ordering::SeqCst), 2);
    clock.advance_secs(15);
    wait_until("roots.resolves.load(Ordering::SeqCst) == 3", || {
        roots.resolves.load(Ordering::SeqCst) == 3
    })
    .await;

    // Recovery re-resolves to the new path and creates a fresh guard.
    *roots.fail.lock().unwrap() = false;
    *roots.path.lock().unwrap() = dir_b.path.clone();
    sleeping(&clock, Duration::from_secs(30)).await;
    clock.advance_secs(30);
    wait_until("roots.resolves.load(Ordering::SeqCst) == 4", || {
        roots.resolves.load(Ordering::SeqCst) == 4
    })
    .await;
    // Wait for the background check to finish online.
    let deadline = Instant::now() + WAIT;
    while manager.source_status(id).await.unwrap().unwrap().state != SourceState::Online {
        assert!(Instant::now() < deadline, "timed out waiting for Online");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    let snapshot = tokio::time::timeout(WAIT, cursor.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(snapshot.entries.iter().any(|entry| entry.name == "b.mkv"));
    drop(cursor);
    assert_eq!(roots.released.load(Ordering::SeqCst), 1);

    manager.remove_source(id).await.unwrap();
    wait_until("roots.released.load(Ordering::SeqCst) == 2", || {
        roots.released.load(Ordering::SeqCst) == 2
    })
    .await;
    // Checks that the guard is not released a second time.
    settle().await;
    assert_eq!(roots.released.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn network_root_not_found_retries_every_60_seconds_only_foreground() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_check_error(Some(FakeError::NotFound));
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_fake_source(&db, "nas", "");
    assert_eq!(
        manager.check(id, false).await.unwrap_err(),
        SourceError::NotFound
    );
    assert_eq!(fs.check_count(), 1);
    sleeping(&clock, Duration::from_secs(60)).await;
    clock.advance_secs(59);
    sleeping(&clock, Duration::from_secs(1)).await;
    assert_eq!(fs.check_count(), 1);
    clock.advance_secs(1);
    wait_until("fs.check_count() == 2", || fs.check_count() == 2).await;
    sleeping(&clock, Duration::from_secs(60)).await;
    clock.advance_secs(60);
    wait_until("fs.check_count() == 3", || fs.check_count() == 3).await;
    manager.set_foreground(false);
    nothing_sleeping(&clock).await;
    clock.advance_secs(180);
    settle().await;
    assert_eq!(fs.check_count(), 3);
}

#[tokio::test]
async fn network_change_builds_fresh_connection_and_keeps_playback() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs1 = FakeFs::new(Some(Arc::new(clock.clone())));
    fs1.set_dir("", vec![make_file("old.mkv", "old.mkv", 1, None)]);
    fs1.set_small_file("movie.mkv", b"old-data");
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
    let media = manager.open_media(id, "movie.mkv").await.unwrap();
    let fs1_checks = fs1.check_count();

    factory.set(address, fs2.clone());
    manager.on_network_changed();
    sleeping(&clock, Duration::from_secs(1)).await;
    clock.advance_secs(1);
    wait_until("fs2.check_count() == 1", || fs2.check_count() == 1).await;
    assert_eq!(fs1.check_count(), fs1_checks);
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
    // Old playback source remains usable.
    assert_eq!(&media.read_at(0, 8).await.unwrap()[..], b"old-data");
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
}

#[tokio::test]
async fn notifications_only_on_real_changes_and_no_connecting_on_background_retry() {
    let _limit = time_limit();
    struct Recorder {
        events: Mutex<Vec<SourceStatusInfo>>,
    }
    impl SourceStatusListener for Recorder {
        fn on_source_status(&self, status: SourceStatusInfo) {
            self.events.lock().unwrap().push(status);
        }
    }
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_check_error(Some(FakeError::Unreachable));
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let recorder = Arc::new(Recorder {
        events: Mutex::new(Vec::new()),
    });
    manager.set_status_listener(Some(recorder.clone()));
    let id = add_fake_source(&db, "nas", "");
    assert_eq!(
        manager.check(id, false).await.unwrap_err(),
        SourceError::Offline
    );
    let last_state = || {
        let events = recorder.events.lock().unwrap();
        events.last().map(|event| event.state.clone())
    };
    wait_until("the Offline notification", || {
        last_state() == Some(SourceState::Offline)
    })
    .await;
    let initial_count = recorder.events.lock().unwrap().len();
    assert!(initial_count >= 1);

    sleeping(&clock, Duration::from_secs(5)).await;
    clock.advance_secs(5);
    wait_until("fs.check_count() == 2", || fs.check_count() == 2).await;
    // The retry has finished once the next one is scheduled.
    sleeping(&clock, Duration::from_secs(15)).await;
    settle().await;
    {
        let events = recorder.events.lock().unwrap();
        assert_eq!(
            events.len(),
            initial_count,
            "background retry emitted status"
        );
        assert!(events
            .iter()
            .skip(initial_count.saturating_sub(1))
            .all(|event| event.state != SourceState::Connecting));
    }

    fs.set_check_error(None);
    manager.reconnect(id).await.unwrap();
    wait_until("the Online notification", || {
        last_state() == Some(SourceState::Online)
    })
    .await;
    let online_count = recorder.events.lock().unwrap().len();
    assert_eq!(
        recorder.events.lock().unwrap().last().unwrap().state,
        SourceState::Online
    );
    for _ in 0..20 {
        let _ = manager.file_system(id).list("").await.unwrap();
    }
    settle().await;
    assert_eq!(recorder.events.lock().unwrap().len(), online_count);
}

#[tokio::test]
async fn rename_preserves_connection_and_status_info_only_has_id() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let (manager, db, factory) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_fake_source(&db, "nas", "");
    let _ = manager.file_system(id).list("").await.unwrap();
    let builds = factory.build_count.load(Ordering::SeqCst);
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
    let renamed = manager.rename_source(id, "Renamed").await.unwrap();
    assert_eq!(renamed.name, "Renamed");
    let status = manager.source_status(id).await.unwrap().unwrap();
    assert_eq!(status.source_id, id);
    assert_eq!(status.state, SourceState::Online);
    assert_eq!(factory.build_count.load(Ordering::SeqCst), builds);
    assert_eq!(fs.check_count(), 1);
    let _ = manager.file_system(id).list("").await.unwrap();
    assert_eq!(factory.build_count.load(Ordering::SeqCst), builds);
}

#[tokio::test]
async fn remove_source_cleanup_steps_are_independent_and_silent_after_removal() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_check_delay(Some(Duration::from_secs(10)));
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_fake_source(&db, "nas", "");
    let checks = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.check(id, false).await }
    });
    wait_until("fs.check_started() == 1", || fs.check_started() == 1).await;
    manager.remove_source(id).await.unwrap();
    clock.advance_secs(10);
    let _ = checks.await;
    assert!(db.get_source(id).unwrap().is_none());
    assert_eq!(
        manager
            .open_folder(id, "", FolderQuery::default())
            .await
            .err()
            .unwrap(),
        SourceError::SourceRemoved
    );

    // A failing cache directory must not skip credential cleanup.
    let blocker = TempDir::new("remove-blocker");
    let blocker_file = blocker.path.join("cache-is-a-file");
    std::fs::write(&blocker_file, b"x").unwrap();
    let db2 = memory_db();
    let store = MemorySecretStore::new();
    store.save("velox.source.one", &Secret::new("pw")).unwrap();
    let factory = TestFactory::new();
    factory.set_default(FakeFs::new(Some(Arc::new(clock.clone()))));
    let manager2 = SourceManager::with_factory(
        Arc::clone(&db2),
        store.clone(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default().with_cache_dir(&blocker_file),
        Arc::new(clock.clone()),
        factory,
    );
    let id2 = add_source(
        &db2,
        SourceKind::Webdav,
        "NAS",
        "https://nas.example/dav/",
        "",
        Some("velox.source.one"),
        &[],
    )
    .id;
    manager2.remove_source(id2).await.unwrap();
    assert!(store.get("velox.source.one").is_none());
    assert_eq!(store.len(), 0);
}

struct ListHookStore {
    inner: Arc<MemorySecretStore>,
    triggered: AtomicBool,
    started: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl ListHookStore {
    fn new(
        started: std::sync::mpsc::SyncSender<()>,
        release: std::sync::mpsc::Receiver<()>,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: MemorySecretStore::new(),
            triggered: AtomicBool::new(false),
            started: Mutex::new(Some(started)),
            release: Mutex::new(Some(release)),
        })
    }
}

impl SecretStore for ListHookStore {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError> {
        self.inner.load(reference)
    }
    fn save(&self, reference: &str, secret: &Secret) -> Result<(), SecretStoreError> {
        self.inner.save(reference, secret)
    }
    fn delete(&self, reference: &str) -> Result<(), SecretStoreError> {
        self.inner.delete(reference)
    }
    fn list(&self) -> Result<Vec<String>, SecretStoreError> {
        if !self.triggered.swap(true, Ordering::SeqCst) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let receiver = self.release.lock().unwrap().take();
            if let Some(receiver) = receiver {
                let _ = receiver.recv();
            }
        }
        self.inner.list()
    }
}

#[tokio::test]
async fn orphan_cleanup_reads_keychain_before_database_to_keep_new_save() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
    let store = ListHookStore::new(started_tx, release_rx);
    let db = memory_db();
    let factory = TestFactory::new();
    factory.set_default(fs);
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        store.clone(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
        factory,
    );
    let clean = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.clean_orphan_secrets().await }
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    // A concurrent save completes between the keychain listing and the DB
    // reference read.
    let reference = new_secret_reference();
    store.inner.save(&reference, &Secret::new("new")).unwrap();
    let _ = add_source(
        &db,
        SourceKind::Webdav,
        "NAS",
        "https://nas.example/dav/",
        "",
        Some(&reference),
        &[],
    );
    release_tx.send(()).unwrap();
    let removed = clean.await.unwrap().unwrap();
    assert_eq!(removed, 0);
    assert_eq!(store.inner.get(&reference).as_deref(), Some("new"));
    assert!(db
        .list_active_credential_refs()
        .unwrap()
        .contains(&reference));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_status_listener_does_not_hold_lock_while_joining_callback() {
    let _limit = time_limit();
    struct BlockingListener {
        entered: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
        proceed: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        manager: Arc<Mutex<Option<Arc<SourceManager>>>>,
        called: AtomicBool,
    }
    impl SourceStatusListener for BlockingListener {
        fn on_source_status(&self, _status: SourceStatusInfo) {
            if !self.called.swap(true, Ordering::SeqCst) {
                if let Some(tx) = self.entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let receiver = self.proceed.lock().unwrap().take();
                if let Some(receiver) = receiver {
                    let _ = receiver.recv();
                }
                if let Some(manager) = self.manager.lock().unwrap().clone() {
                    manager.set_status_listener(None);
                }
            }
        }
    }
    struct DummyListener;
    impl SourceStatusListener for DummyListener {
        fn on_source_status(&self, _status: SourceStatusInfo) {}
    }
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let (manager, db, _) = manager_with(
        fs,
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_fake_source(&db, "nas", "");
    let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(0);
    let (proceed_tx, proceed_rx) = std::sync::mpsc::sync_channel(0);
    let slot = Arc::new(Mutex::new(Some(Arc::clone(&manager))));
    let listener = Arc::new(BlockingListener {
        entered: Mutex::new(Some(entered_tx)),
        proceed: Mutex::new(Some(proceed_rx)),
        manager: slot,
        called: AtomicBool::new(false),
    });
    manager.set_status_listener(Some(listener));
    let check = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.check(id, false).await }
    });
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap())
        .await
        .unwrap();
    let replace = tokio::task::spawn_blocking({
        let manager = Arc::clone(&manager);
        move || manager.set_status_listener(Some(Arc::new(DummyListener)))
    });
    // Gives `replace` time to start. Starting later only tests less.
    tokio::time::sleep(Duration::from_millis(30)).await;
    proceed_tx.send(()).unwrap();
    tokio::time::timeout(WAIT, replace)
        .await
        .expect("set_status_listener deadlocked")
        .unwrap();
    let _ = check.await;
    manager.set_status_listener(None);
}

/// True once a finished cache file (not a temporary one) exists under `dir`.
fn has_cache_file(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                has_cache_file(&path)
            } else {
                !entry.file_name().to_string_lossy().starts_with(".tmp-")
            }
        })
    })
}
