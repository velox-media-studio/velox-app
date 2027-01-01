use crate::common;

use std::sync::atomic::{AtomicUsize, Ordering};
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
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        secrets,
        PathLocalRoots::boxed(),
        config,
        clock_arc,
        factory.clone(),
    );
    (manager, db, factory)
}

fn add_fake_source(db: &VeloxDatabase, name: &str, options: &str) -> u64 {
    let address = format!("https://{name}.example/dav/");
    add_source(db, SourceKind::Webdav, name, &address, options, None, &[]).id
}

#[tokio::test]
async fn lazy_build_and_concurrent_first_use_build_and_check_once() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let secrets = MemorySecretStore::new();
    let (manager, db, factory) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let source_id = add_fake_source(&db, "nas", r#"{"username":"alice"}"#);
    assert_eq!(factory.build_count.load(Ordering::SeqCst), 0);
    assert_eq!(fs.check_count(), 0);

    let mut handles = Vec::new();
    for _ in 0..100 {
        let manager = Arc::clone(&manager);
        handles.push(tokio::spawn(async move {
            manager
                .open_folder(source_id, "", FolderQuery::default())
                .await
        }));
    }
    for handle in handles {
        let mut cursor = handle.await.unwrap().unwrap();
        let snapshot = cursor.next().await.unwrap().unwrap();
        assert!(snapshot.complete);
        drop(cursor);
    }
    assert_eq!(factory.build_count.load(Ordering::SeqCst), 1);
    assert_eq!(fs.check_count(), 1);
    assert_eq!(fs.list_count(), 100);
}

#[tokio::test]
async fn wrong_password_blocks_all_operations_and_auto_retries_only_twice() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    fs.set_check_error(Some(FakeError::Unauthorized));
    let secrets = MemorySecretStore::new();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let source_id = add_fake_source(&db, "nas", r#"{"username":"alice"}"#);

    let mut handles = Vec::new();
    for _ in 0..50 {
        let manager = Arc::clone(&manager);
        handles.push(tokio::spawn(async move {
            let mut cursor = manager
                .open_folder(source_id, "", FolderQuery::default())
                .await?;
            let error = match cursor.next().await {
                Some(Err(error)) => error,
                other => panic!("expected error, got {other:?}"),
            };
            Err::<(), _>(error)
        }));
    }
    for handle in handles {
        let err = handle.await.unwrap().err().unwrap();
        assert_eq!(err, SourceError::WrongPassword);
    }
    assert_eq!(fs.check_count(), 1);
    assert_eq!(fs.list_count(), 0);
    let status = manager.list_sources().await.unwrap();
    assert_eq!(status[0].state, SourceState::WrongPassword);

    // Subsequent operations do not touch the network at all.
    let err = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .err()
        .unwrap();
    assert_eq!(err, SourceError::WrongPassword);
    assert_eq!(fs.check_count(), 1);

    // First automatic retry after ten minutes; second one hour after block.
    sleeping(&clock, Duration::from_secs(600)).await;
    clock.advance_secs(601);
    wait_until("fs.check_count() == 2", || fs.check_count() == 2).await;
    assert_eq!(fs.check_count(), 2);
    sleeping(&clock, Duration::from_secs(2999)).await;
    clock.advance_secs(2999); // now 3600s after block
    wait_until("fs.check_count() == 3", || fs.check_count() == 3).await;
    assert_eq!(fs.check_count(), 3);
    // After the second retry nothing is scheduled any more.
    nothing_sleeping(&clock).await;
    clock.advance_secs(10_000);
    settle().await;
    assert_eq!(fs.check_count(), 3, "no automatic retries after the second");

    // Explicit reconnect is allowed once per click.
    let err = manager.reconnect(source_id).await.unwrap_err();
    assert_eq!(err, SourceError::WrongPassword);
    assert_eq!(fs.check_count(), 4);
    let err = manager.reconnect(source_id).await.unwrap_err();
    assert_eq!(err, SourceError::WrongPassword);
    assert_eq!(fs.check_count(), 5);

    // A successful reconnect clears the block.
    fs.set_check_error(None);
    manager.reconnect(source_id).await.unwrap();
    assert_eq!(fs.check_count(), 6);
    let status = manager.list_sources().await.unwrap();
    assert_eq!(status[0].state, SourceState::Online);
}

#[tokio::test]
async fn subpath_unauthorized_is_permission_denied_with_account_and_not_blocked() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_dir("private", "private", None)]);
    fs.set_list_error("private", FakeError::Unauthorized);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let source_id = add_fake_source(&db, "nas", r#"{"username":"alice"}"#);
    // Make the source online first.
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let _ = cursor.next().await.unwrap().unwrap();
    drop(cursor);

    let mut cursor = manager
        .open_folder(source_id, "private", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    match err {
        SourceError::PermissionDenied { ref account } => {
            assert_eq!(account.as_deref(), Some("alice"));
            assert_eq!(err.account_name(), Some("alice"));
        }
        other => panic!("expected permission denied, got {other:?}"),
    }
    assert!(!format!("{err:?}").contains("alice"));
    assert!(!err.to_string().contains("alice"));
    let status = manager.list_sources().await.unwrap();
    assert_eq!(status[0].state, SourceState::Online);
    // Root still works and no password block was applied.
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    assert!(cursor.next().await.unwrap().unwrap().complete);
}

#[tokio::test]
async fn status_tracks_online_throttled_last_connected_and_offline_exact_time() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let source_id = add_fake_source(&db, "nas", "");

    let initial = manager.source_status(source_id).await.unwrap().unwrap();
    assert_eq!(initial.state, SourceState::Unknown);
    assert_eq!(initial.last_connected_at_epoch_sec, None);

    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let _ = cursor.next().await.unwrap().unwrap();
    drop(cursor);
    let start_epoch = 1_700_000_000i64;
    let db_source = db.get_source(source_id).unwrap().unwrap();
    assert_eq!(db_source.last_connected_at_epoch_sec, Some(start_epoch));
    assert!(db_source.available);
    let status = manager.source_status(source_id).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::Online);
    assert_eq!(status.last_connected_at_epoch_sec, Some(start_epoch));

    // Within ten minutes the timestamp is updated in memory but not written.
    clock.advance_secs(100);
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let _ = cursor.next().await.unwrap().unwrap();
    drop(cursor);
    assert_eq!(
        db.get_source(source_id)
            .unwrap()
            .unwrap()
            .last_connected_at_epoch_sec,
        Some(start_epoch)
    );
    assert_eq!(
        manager
            .source_status(source_id)
            .await
            .unwrap()
            .unwrap()
            .last_connected_at_epoch_sec,
        Some(start_epoch + 100)
    );

    // After ten minutes it is persisted while still online.
    clock.advance_secs(600);
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let _ = cursor.next().await.unwrap().unwrap();
    drop(cursor);
    assert_eq!(
        db.get_source(source_id)
            .unwrap()
            .unwrap()
            .last_connected_at_epoch_sec,
        Some(start_epoch + 700)
    );

    // Going offline persists the exact last successful connection time.
    fs.set_list_error("", FakeError::Unreachable);
    fs.set_check_error(Some(FakeError::Unreachable));
    clock.advance_secs(50);
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    assert_eq!(err, SourceError::Offline);
    let db_source = db.get_source(source_id).unwrap().unwrap();
    assert_eq!(
        db_source.last_connected_at_epoch_sec,
        Some(start_epoch + 700)
    );
    assert!(!db_source.available);
    let status = manager.source_status(source_id).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::Offline);
}

#[tokio::test]
async fn offline_retries_follow_5_15_30_60_and_stop_in_background() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![]);
    fs.set_check_error(Some(FakeError::Unreachable));
    let secrets = MemorySecretStore::new();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let source_id = add_fake_source(&db, "nas", "");
    let err = manager.check(source_id, false).await.unwrap_err();
    assert_eq!(err, SourceError::Offline);
    assert_eq!(fs.check_count(), 1);
    assert_eq!(
        manager
            .source_status(source_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SourceState::Offline
    );

    // 5s delay.
    sleeping(&clock, Duration::from_secs(5)).await;
    clock.advance_secs(4);
    sleeping(&clock, Duration::from_secs(1)).await;
    assert_eq!(fs.check_count(), 1);
    clock.advance_secs(1);
    wait_until("fs.check_count() == 2", || fs.check_count() == 2).await;
    // 15s delay after failure.
    sleeping(&clock, Duration::from_secs(15)).await;
    clock.advance_secs(14);
    sleeping(&clock, Duration::from_secs(1)).await;
    assert_eq!(fs.check_count(), 2);
    clock.advance_secs(1);
    wait_until("fs.check_count() == 3", || fs.check_count() == 3).await;
    // 30s delay.
    sleeping(&clock, Duration::from_secs(30)).await;
    clock.advance_secs(29);
    sleeping(&clock, Duration::from_secs(1)).await;
    assert_eq!(fs.check_count(), 3);
    clock.advance_secs(1);
    wait_until("fs.check_count() == 4", || fs.check_count() == 4).await;
    // 60s delay and repeat.
    sleeping(&clock, Duration::from_secs(60)).await;
    clock.advance_secs(59);
    sleeping(&clock, Duration::from_secs(1)).await;
    assert_eq!(fs.check_count(), 4);
    clock.advance_secs(1);
    wait_until("fs.check_count() == 5", || fs.check_count() == 5).await;
    sleeping(&clock, Duration::from_secs(60)).await;
    clock.advance_secs(60);
    wait_until("fs.check_count() == 6", || fs.check_count() == 6).await;

    // Background has no timers.
    sleeping(&clock, Duration::from_secs(60)).await;
    manager.set_foreground(false);
    nothing_sleeping(&clock).await;
    let before = fs.check_count();
    clock.advance_secs(10_000);
    settle().await;
    assert_eq!(fs.check_count(), before);
}

#[tokio::test]
async fn network_change_waits_one_second_and_checks_four_at_a_time() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_check_delay(Some(Duration::from_secs(10)));
    let secrets = MemorySecretStore::new();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    for index in 0..6 {
        add_fake_source(&db, &format!("nas{index}"), "");
    }
    manager.on_network_changed();
    sleeping(&clock, Duration::from_secs(1)).await;
    clock.advance(Duration::from_millis(999));
    sleeping(&clock, Duration::from_millis(1)).await;
    assert_eq!(fs.check_started(), 0);
    clock.advance(Duration::from_millis(1));
    wait_until("fs.check_started() == 4", || fs.check_started() == 4).await;
    assert_eq!(fs.max_check_active(), 4);
    sleeping_n(&clock, Duration::from_secs(10), 4).await;
    clock.advance_secs(10);
    wait_until("fs.check_started() == 6", || fs.check_started() == 6).await;
    assert_eq!(fs.max_check_active(), 4);
    sleeping_n(&clock, Duration::from_secs(10), 2).await;
    clock.advance_secs(10);
    wait_until("fs.check_count() == 6", || fs.check_count() == 6).await;
}

#[tokio::test]
async fn old_filesystem_stays_usable_when_source_changes_and_removed_source_gone() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs1 = FakeFs::new(Some(Arc::new(clock.clone())));
    fs1.set_dir("", vec![make_file("old.mkv", "old.mkv", 1, None)]);
    fs1.set_list_delay("", Duration::from_secs(1));
    let fs2 = FakeFs::new(Some(Arc::new(clock.clone())));
    fs2.set_dir("", vec![make_file("new.mkv", "new.mkv", 1, None)]);
    let secrets = MemorySecretStore::new();
    let db = memory_db();
    let factory = TestFactory::new();
    let address = "https://nas.example/dav/";
    factory.set(address, fs1.clone());
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        secrets,
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        clock_arc,
        factory.clone(),
    );
    let source_id = add_source(&db, SourceKind::Webdav, "NAS", address, "", None, &[]).id;

    let mut old_cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while fs1.list_count() == 0 {
        assert!(Instant::now() < deadline, "initial listing did not start");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // Renaming keeps the existing connection; trusting a new certificate
    // invalidates it so the next open builds with the changed factory.
    factory.set(address, fs2.clone());
    let renamed = manager.rename_source(source_id, "Renamed").await.unwrap();
    assert_eq!(renamed.name, "Renamed");
    let mut still_old = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while fs1.list_count() < 2 {
        assert!(
            Instant::now() < deadline,
            "old connection listing did not start"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    sleeping_n(&clock, Duration::from_secs(1), 2).await;
    clock.advance_secs(1);
    let old_snapshot = loop {
        let snapshot = still_old.next().await.unwrap().unwrap();
        if snapshot.complete {
            break snapshot;
        }
    };
    assert_eq!(old_snapshot.entries[0].name, "old.mkv");
    drop(still_old);
    manager
        .trust_certificate(source_id, &"aa".repeat(32))
        .await
        .unwrap();
    let mut new_cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let new_snapshot = new_cursor.next().await.unwrap().unwrap();
    assert_eq!(new_snapshot.entries[0].name, "new.mkv");
    drop(new_cursor);

    clock.advance_secs(1);
    let old_snapshot = loop {
        let snapshot = old_cursor.next().await.unwrap().unwrap();
        if snapshot.complete {
            break snapshot;
        }
    };
    assert_eq!(old_snapshot.entries[0].name, "old.mkv");

    // Removing the source revokes access and deletes cached data.
    let cache_dir = TempDir::new("remove-cache");
    let cache = DirectoryCache::new(&cache_dir.path);
    cache.store_raw(source_id, "", &[], false).await.unwrap();
    assert_eq!(cache.entry_count(), 1);
    manager.remove_source(source_id).await.unwrap();
    let err = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .err()
        .unwrap();
    assert_eq!(err, SourceError::SourceRemoved);
    assert!(manager.list_sources().await.unwrap().is_empty());
    assert!(db.get_source(source_id).unwrap().is_none());
    // Verify cache removal through the manager's configured cache.
    let cache_dir2 = TempDir::new("remove-cache2");
    let db2 = memory_db();
    let factory2 = TestFactory::new();
    factory2.set_default(fs2.clone());
    let clock2 = FakeClock::new(1_700_000_000);
    let manager2 = SourceManager::with_factory(
        Arc::clone(&db2),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir2.path),
        Arc::new(clock2),
        factory2,
    );
    let id2 = add_source(&db2, SourceKind::Webdav, "NAS", address, "", None, &[]).id;
    let mut cursor = manager2
        .open_folder(id2, "", FolderQuery::default())
        .await
        .unwrap();
    let _ = cursor.next().await.unwrap().unwrap();
    drop(cursor);
    let deadline = Instant::now() + WAIT;
    while !std::fs::read_dir(&cache_dir2.path)
        .map(|rd| rd.count() > 0)
        .unwrap_or(false)
    {
        assert!(Instant::now() < deadline, "cache write did not complete");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    manager2.remove_source(id2).await.unwrap();
    assert!(std::fs::read_dir(&cache_dir2.path)
        .map(|rd| rd.count() == 0)
        .unwrap_or(true));
}

#[tokio::test]
async fn keychain_locked_and_unavailable_are_not_wrong_password() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    let store = MemorySecretStore::new();
    store.save("velox.source.one", &Secret::new("pw")).unwrap();
    let secrets: Arc<dyn SecretStore> = store.clone();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let address = "https://locked.example/dav/";
    let source_id = add_source(
        &db,
        SourceKind::Webdav,
        "Locked",
        address,
        r#"{"username":"alice","login_method":"basic"}"#,
        Some("velox.source.one"),
        &[],
    )
    .id;
    store.set_fail_load(Some(SecretStoreError::Locked));
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    assert_eq!(err, SourceError::KeychainLocked);
    let status = manager.source_status(source_id).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::KeychainUnavailable);

    store.set_fail_load(Some(SecretStoreError::Unavailable));
    let err = manager.reconnect(source_id).await.unwrap_err();
    assert_eq!(err, SourceError::KeychainUnavailable);
    assert_eq!(fs.check_count(), 0);
}

#[tokio::test]
async fn orphan_cleanup_preserves_pending_and_foreign_keys() {
    let _limit = time_limit();
    let store = MemorySecretStore::new();
    store
        .save("velox.source.active", &Secret::new("a"))
        .unwrap();
    store
        .save("velox.source.orphan", &Secret::new("b"))
        .unwrap();
    store
        .save("velox.source.pending", &Secret::new("c"))
        .unwrap();
    store.save("other.app.key", &Secret::new("d")).unwrap();
    let service = SecretService::new(store.clone());
    let guard = service.mark_pending("velox.source.pending");
    let all = service.list().await.unwrap();
    let removed = service
        .remove_orphans_from(
            all,
            &["velox.source.active".to_string()],
            &service.pending_snapshot(),
        )
        .await
        .unwrap();
    assert_eq!(removed, 1);
    assert!(store.get("velox.source.active").is_some());
    assert!(store.get("velox.source.pending").is_some());
    assert!(store.get("velox.source.orphan").is_none());
    assert!(store.get("other.app.key").is_some());
    drop(guard);
    let all = service.list().await.unwrap();
    let removed = service
        .remove_orphans_from(all, &[], &service.pending_snapshot())
        .await
        .unwrap();
    assert_eq!(removed, 2);
    assert!(store.get("velox.source.pending").is_none());
    assert!(store.get("other.app.key").is_some());
}

#[tokio::test]
async fn local_missing_root_is_offline_and_custom_roots_guard_releases() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let dir = TempDir::new("local-offline");
    let db = memory_db();
    let secrets = MemorySecretStore::new();
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let manager = SourceManager::new(
        Arc::clone(&db),
        secrets,
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        clock_arc,
    );
    let path = dir.path.display().to_string();
    let source = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap()
        .save("Local", false, &[])
        .await
        .unwrap();
    std::fs::remove_dir_all(&dir.path).unwrap();
    let mut cursor = manager
        .open_folder(source.id, "", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    assert_eq!(err, SourceError::Offline);
    let status = manager.source_status(source.id).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::Offline);

    // Fake Android-style roots with an opaque address, real path and release guard.
    struct FakeRoots {
        root: std::path::PathBuf,
        opaque: String,
        released: Arc<AtomicUsize>,
    }
    impl LocalRoots for FakeRoots {
        fn resolve(&self, address: &str) -> Result<LocalRoot, SourceError> {
            if address != self.opaque {
                return Err(SourceError::InvalidAddress {
                    code: AddressErrorCode::UnsupportedKind,
                });
            }
            let released = Arc::clone(&self.released);
            Ok(LocalRoot {
                fs: Arc::new(velox_protocol::LocalFileSystem::new(&self.root)),
                real_path: Some(self.root.clone()),
                guard: Some(LocalRootGuard::new(move || {
                    released.fetch_add(1, Ordering::SeqCst);
                })),
            })
        }
    }
    let root_dir = TempDir::new("android-root");
    std::fs::write(root_dir.path.join("movie.mkv"), b"x").unwrap();
    let released = Arc::new(AtomicUsize::new(0));
    let opaque = "content://tree/primary".to_string();
    let roots: Arc<dyn LocalRoots> = Arc::new(FakeRoots {
        root: root_dir.path.clone(),
        opaque: opaque.clone(),
        released: Arc::clone(&released),
    });
    let db2 = memory_db();
    let clock2 = FakeClock::new(1_700_000_000);
    let manager2 = SourceManager::new(
        Arc::clone(&db2),
        MemorySecretStore::new(),
        roots,
        SourceManagerConfig::default(),
        Arc::new(clock2),
    );
    let connection = manager2
        .connect(Draft::new(SourceKind::Local, &opaque))
        .await
        .unwrap();
    assert_eq!(connection.canonical_address(), opaque);
    let saved = connection.save("Phone", false, &[]).await.unwrap();
    drop(connection);
    assert_eq!(released.load(Ordering::SeqCst), 1);
    let real = manager2.real_path(saved.id, "movie.mkv").await.unwrap();
    assert_eq!(real, Some(root_dir.path.join("movie.mkv")));
    assert!(root_dir.path.join("movie.mkv").exists());
    drop(manager2);
    assert!(released.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn status_notifications_are_serial_coalesced_and_deliver_final() {
    let _limit = time_limit();
    struct Recorder {
        events: Mutex<Vec<SourceStatusInfo>>,
        threads: Mutex<Vec<std::thread::ThreadId>>,
    }
    impl SourceStatusListener for Recorder {
        fn on_source_status(&self, status: SourceStatusInfo) {
            self.threads
                .lock()
                .unwrap()
                .push(std::thread::current().id());
            self.events.lock().unwrap().push(status);
        }
    }
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![]);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let recorder = Arc::new(Recorder {
        events: Mutex::new(Vec::new()),
        threads: Mutex::new(Vec::new()),
    });
    manager.set_status_listener(Some(recorder.clone()));
    let source_id = add_fake_source(&db, "nas", "");

    // Rapidly toggle online -> offline -> online with user-forced checks; recent
    // failed checks are reused for two seconds by non-forced checks.
    manager.check(source_id, false).await.unwrap();
    fs.set_check_error(Some(FakeError::Unreachable));
    let _ = manager.check(source_id, true).await;
    fs.set_check_error(None);
    manager.check(source_id, true).await.unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        let last = recorder.events.lock().unwrap().last().cloned();
        if last
            .as_ref()
            .is_some_and(|s| s.state == SourceState::Online)
        {
            break;
        }
        assert!(Instant::now() < deadline, "final status not delivered");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let events = recorder.events.lock().unwrap();
    assert!(events.len() < 7, "events should be coalesced");
    assert!(events.iter().all(|event| event.source_id == source_id));
    let threads = recorder.threads.lock().unwrap();
    assert!(threads.iter().all(|id| *id != std::thread::current().id()));
    assert!(threads.windows(2).all(|pair| pair[0] == pair[1]));
}

#[tokio::test]
async fn missing_folder_sets_not_found_status() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_list_error("", FakeError::NotFound);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let source_id = add_fake_source(&db, "nas", "");
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    assert_eq!(err, SourceError::NotFound);
    let status = manager.source_status(source_id).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::NotFound);
    assert!(!db.get_source(source_id).unwrap().unwrap().available);
}

#[tokio::test]
async fn available_flag_is_written_only_when_it_changes() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) =
        manager_with(fs.clone(), &clock, secrets, SourceManagerConfig::default());
    let source_id = add_fake_source(&db, "nas", "");
    let revisions = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&revisions);
    db.set_revision_listener(Some(Arc::new(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    })));
    for _ in 0..4 {
        let mut cursor = manager
            .open_folder(source_id, "", FolderQuery::default())
            .await
            .unwrap();
        let _ = cursor.next().await.unwrap().unwrap();
    }
    assert_eq!(revisions.load(Ordering::SeqCst), 0);
    fs.set_list_error("", FakeError::Unreachable);
    fs.set_check_error(Some(FakeError::Unreachable));
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let _ = cursor.next().await.unwrap().unwrap_err();
    assert!(revisions.load(Ordering::SeqCst) >= 1);
    let after_offline = revisions.load(Ordering::SeqCst);
    // Further offline checks do not rewrite available=false.
    let _ = manager.check(source_id, false).await;
    let _ = manager.check(source_id, false).await;
    assert_eq!(revisions.load(Ordering::SeqCst), after_offline);
}
