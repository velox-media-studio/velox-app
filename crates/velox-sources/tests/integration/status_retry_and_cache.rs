use crate::common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::webdav::*;
use common::*;
use velox_model::library::{FolderKind, LibraryFolderRule, SourceKind};
use velox_protocol::{FileSystem, ProtocolError};
use velox_sources::*;
use velox_storage::VeloxDatabase;

async fn wait_cache_file(dir: &std::path::Path) {
    let deadline = Instant::now() + WAIT;
    loop {
        let found = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten().any(|entry| {
                    let path = entry.path();
                    if path.is_dir() {
                        std::fs::read_dir(path)
                            .map(|inner| inner.flatten().any(|file| file.path().is_file()))
                            .unwrap_or(false)
                    } else {
                        true
                    }
                })
            })
            .unwrap_or(false);
        if found {
            return;
        }
        assert!(Instant::now() < deadline, "cache file not written");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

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

fn add_webdav(db: &VeloxDatabase, name: &str, options: &str) -> u64 {
    add_source(
        db,
        SourceKind::Webdav,
        name,
        &format!("https://{name}.example/dav/"),
        options,
        None,
        &[],
    )
    .id
}

#[tokio::test]
async fn plain_success_never_clears_rejected_password_and_smb_reads_finish_while_blocked() {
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
    let id = add_source(
        &db,
        SourceKind::Smb,
        "NAS",
        "smb://nas/share",
        "",
        None,
        &[],
    )
    .id;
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
    fs.set_check_error(None);

    // New operations are rejected immediately, but an already-open SMB file
    // may finish reading on its existing connection without clearing the block.
    assert!(matches!(
        managed.list("").await.err().unwrap(),
        ProtocolError::Unauthorized
    ));
    assert_eq!(
        manager.open_media(id, "a.mkv").await.err().unwrap(),
        SourceError::WrongPassword
    );
    assert_eq!(&media.read_at(0, 4).await.unwrap()[..], b"data");
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::WrongPassword
    );

    // A real login check clears it.
    assert_eq!(
        manager.reconnect(id).await.unwrap().state,
        SourceState::Online
    );
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
}

#[tokio::test]
async fn operation_timeout_with_healthy_root_stays_online_and_failure_check_is_fresh() {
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
    let id = add_webdav(&db, "nas", "");
    let managed = manager.file_system(id);
    let mut listing = managed.list("").await.unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());
    assert_eq!(fs.check_count(), 1);

    fs.set_list_error("", FakeError::Timeout);
    let err = managed.list("").await.err().unwrap();
    assert!(matches!(err, ProtocolError::Timeout(_)), "{err:?}");
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
    assert_eq!(fs.check_count(), 2, "stale ok check result was reused");

    fs.set_list_error("", FakeError::Interrupted);
    let err = managed.list("").await.err().unwrap();
    assert!(matches!(err, ProtocolError::Interrupted(_)), "{err:?}");
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );

    // A failed check may be reused within two seconds.
    fs.set_check_error(Some(FakeError::Unreachable));
    assert_eq!(
        manager.check(id, false).await.unwrap_err(),
        SourceError::Offline
    );
    let checks = fs.check_count();
    clock.advance_secs(1);
    assert_eq!(
        manager.check(id, false).await.unwrap_err(),
        SourceError::Offline
    );
    assert_eq!(fs.check_count(), checks);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn check_flights_are_bound_to_connection_generation_and_stale_waiters_retry() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs1 = FakeFs::new(Some(Arc::new(clock.clone())));
    fs1.set_dir("", vec![make_file("old.mkv", "old.mkv", 1, None)]);
    fs1.set_check_delay(Some(Duration::from_secs(10)));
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
    let first = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.check(id, false).await }
    });
    wait_until("fs1.check_started() == 1", || fs1.check_started() == 1).await;

    factory.set(address, fs2.clone());
    manager
        .trust_certificate(id, &"aa".repeat(32))
        .await
        .unwrap();
    let second = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.check(id, false).await }
    });
    let second = tokio::time::timeout(WAIT, second)
        .await
        .expect("new generation joined old check")
        .unwrap();
    assert!(second.is_ok(), "{second:?}");
    let first = tokio::time::timeout(WAIT, first)
        .await
        .expect("stale waiter did not retry")
        .unwrap();
    assert!(first.is_ok(), "{first:?}");
    // The stale waiter either joins the second check or, if that one already
    // finished, runs its own on the new connection.
    assert!((1..=2).contains(&fs2.check_count()));
    clock.advance_secs(10);
    // Checks that the abandoned check changes nothing.
    settle().await;
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
}

struct PauseFactory {
    first_started: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    builds: AtomicUsize,
    fs: Arc<dyn FileSystem>,
}

impl BackendFactory for PauseFactory {
    fn build(&self, spec: &BackendSpec) -> Result<BuiltFs, SourceError> {
        let count = self.builds.fetch_add(1, Ordering::SeqCst);
        if count == 0 {
            if let Some(tx) = self.first_started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
        Ok(BuiltFs {
            fs: Arc::clone(&self.fs),
            real_path: None,
            guard: None,
            encrypted: false,
            canonical_address: spec.address.clone(),
            login_method: Some(LoginMethod::Local),
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn check_source_retries_when_generation_changes_during_build() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
    let factory = Arc::new(PauseFactory {
        first_started: Mutex::new(Some(started_tx)),
        release: Mutex::new(Some(release_rx)),
        builds: AtomicUsize::new(0),
        fs: Arc::clone(&fs) as Arc<dyn FileSystem>,
    });
    let db = memory_db();
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
        factory.clone(),
    );
    let address = "https://nas.example/dav/";
    let id = add_source(&db, SourceKind::Webdav, "NAS", address, "", None, &[]).id;
    let check = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.check(id, false).await }
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    manager
        .trust_certificate(id, &"aa".repeat(32))
        .await
        .unwrap();
    let _ = release_tx.send(());
    let result = tokio::time::timeout(WAIT, check)
        .await
        .expect("check stuck")
        .unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(factory.builds.load(Ordering::SeqCst), 2);
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
}

#[tokio::test]
async fn background_network_change_and_long_background_return_trigger_checks() {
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
    manager.set_foreground(false);
    manager.on_network_changed();
    clock.advance_secs(2);
    nothing_sleeping(&clock).await;
    settle().await;
    assert_eq!(fs2.check_count(), 0);
    manager.set_foreground(true);
    sleeping(&clock, Duration::from_secs(1)).await;
    clock.advance_secs(1);
    wait_until("fs2.check_count() >= 1", || fs2.check_count() >= 1).await;
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );

    // Returning after more than five minutes checks online sources again, four
    // at a time.
    let clock2 = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock2.clone())));
    fs.set_dir("", vec![]);
    let (manager2, db2, _) = manager_with(
        fs.clone(),
        &clock2,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    for index in 0..6 {
        let id = add_webdav(&db2, &format!("nas{index}"), "");
        let _ = manager2.file_system(id).list("").await.unwrap();
    }
    fs.set_check_delay(Some(Duration::from_secs(10)));
    let started_before = fs.check_started();
    manager2.set_foreground(false);
    clock2.advance_secs(301);
    manager2.set_foreground(true);
    wait_until("fs.check_started() >= started_before + 4", || {
        fs.check_started() >= started_before + 4
    })
    .await;
    assert_eq!(fs.max_check_active(), 4);
    sleeping_n(&clock2, Duration::from_secs(10), 4).await;
    clock2.advance_secs(10);
    wait_until("fs.check_started() >= started_before + 6", || {
        fs.check_started() >= started_before + 6
    })
    .await;
    assert!(fs.max_check_active() <= 4);
    sleeping_n(&clock2, Duration::from_secs(10), 2).await;
    clock2.advance_secs(10);
    wait_until("fs.check_count() >= 6", || fs.check_count() >= 6).await;
}

#[tokio::test]
async fn keychain_unavailable_source_is_retried_on_foreground() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![]);
    let store = MemorySecretStore::new();
    store.save("velox.source.x", &Secret::new("pw")).unwrap();
    store.set_fail_load(Some(SecretStoreError::Locked));
    let db = memory_db();
    let factory = TestFactory::new();
    factory.set_default(fs.clone());
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        store.clone(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
        factory,
    );
    let id = add_source(
        &db,
        SourceKind::Webdav,
        "NAS",
        "https://nas.example/dav/",
        r#"{"username":"alice"}"#,
        Some("velox.source.x"),
        &[],
    )
    .id;
    assert_eq!(
        manager.check(id, false).await.unwrap_err(),
        SourceError::KeychainLocked
    );
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::KeychainUnavailable
    );
    store.set_fail_load(None);
    manager.set_foreground(false);
    manager.set_foreground(true);
    wait_until("fs.check_count() >= 1", || fs.check_count() >= 1).await;
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
}

#[tokio::test]
async fn protocol_errors_are_preserved_and_read_failure_returns_immediately() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("movie.mkv", "movie.mkv", 4, None)]);
    fs.set_small_file("movie.mkv", b"data");
    fs.set_small_file("small.bin", b"12345");
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_webdav(&db, "nas", "");
    let managed = manager.file_system(id);
    let mut listing = managed.list("").await.unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());

    fs.set_list_error("", FakeError::SourceChanged);
    assert!(matches!(
        managed.list("").await.err().unwrap(),
        ProtocolError::SourceChanged
    ));
    fs.set_list_error("", FakeError::Timeout);
    assert!(matches!(
        managed.list("").await.err().unwrap(),
        ProtocolError::Timeout(_)
    ));
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
    fs.set_list_error("", FakeError::RangeNotSupported);
    assert!(matches!(
        managed.list("").await.err().unwrap(),
        ProtocolError::RangeNotSupported
    ));
    fs.clear_list_error("");
    fs.set_open_error("x.mkv", FakeError::TooLarge);
    assert!(matches!(
        managed.open("x.mkv").await.err().unwrap(),
        ProtocolError::TooLarge(_)
    ));
    fs.set_open_error("x.mkv", FakeError::RangeNotSupported);
    assert!(matches!(
        managed.open("x.mkv").await.err().unwrap(),
        ProtocolError::RangeNotSupported
    ));

    // read_at timeout returns immediately and checks in the background.
    fs.set_media_read_error("movie.mkv", Some(FakeError::Timeout));
    let media = manager.open_media(id, "movie.mkv").await.unwrap();
    fs.set_check_delay(Some(Duration::from_secs(10)));
    // The status check sleeps on the frozen fake clock, so read_at returning
    // proves that it does not wait for the check.
    let result = tokio::time::timeout(WAIT, media.read_at(0, 4))
        .await
        .expect("read_at waited for status check");
    assert!(
        matches!(result, Err(ProtocolError::Timeout(_))),
        "{result:?}"
    );
    wait_until("fs.check_started() >= 2", || fs.check_started() >= 2).await;
    sleeping(&clock, Duration::from_secs(10)).await;
    clock.advance_secs(10);
    nothing_sleeping(&clock).await;
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );

    // Unauthorized on read_at blocks immediately.
    fs.set_check_delay(None);
    fs.set_media_read_error("movie.mkv", Some(FakeError::Unauthorized));
    let media = manager.open_media(id, "movie.mkv").await.unwrap();
    assert!(matches!(
        media.read_at(0, 4).await.unwrap_err(),
        ProtocolError::Unauthorized
    ));
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::WrongPassword
    );
}

#[tokio::test]
async fn removed_source_is_interrupted_not_not_found_and_offline_operations_fail_fast() {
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
    let id = add_webdav(&db, "nas", "");
    let managed = manager.file_system(id);
    let mut listing = managed.list("").await.unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());

    fs.set_check_error(Some(FakeError::Unreachable));
    fs.set_list_error("", FakeError::Unreachable);
    assert!(matches!(
        managed.list("").await.err().unwrap(),
        ProtocolError::Unreachable(_)
    ));
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Offline
    );
    let checks = fs.check_count();
    fs.set_list_delay("", Duration::from_secs(20));
    // The 20 s list delay is on the frozen fake clock, so returning at all
    // proves that the offline source was not listed.
    let err = tokio::time::timeout(WAIT, managed.list(""))
        .await
        .expect("offline operation waited for list timeout")
        .err()
        .unwrap();
    assert!(matches!(err, ProtocolError::Unreachable(_)), "{err:?}");
    assert_eq!(fs.check_count(), checks, "failure check not coalesced");

    manager.remove_source(id).await.unwrap();
    let err = managed.list("").await.err().unwrap();
    assert!(
        matches!(err, ProtocolError::Interrupted(_)),
        "removed source produced {err:?}"
    );
}

#[tokio::test]
async fn cache_write_guards_are_independent_and_browse_does_not_wait_forever_for_cache() {
    let _limit = time_limit();
    let dir = TempDir::new("guard-cache");
    let cache = DirectoryCache::new(&dir.path);
    let guard1 = cache.begin_write(1, "");
    let guard2 = cache.begin_write(1, "");
    drop(guard1);
    let waiter = tokio::time::timeout(Duration::from_millis(300), cache.load_raw(1, "")).await;
    let leaked = waiter.is_err();
    // Dropping the guard must wake any waiter blocked on it even if the waiter
    // was cancelled at the future level.
    drop(guard2);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        leaked,
        "first guard drop completed the second guard's registration"
    );
    assert!(cache.load_raw(1, "").await.is_none());
}

#[tokio::test]
async fn stale_cache_keeps_read_time_and_tracks_refresh_failure_reason() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let cache_dir = TempDir::new("stale-time");
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("old.mkv", "old.mkv", 1, None)]);
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
    );
    let id = add_webdav(&db, "nas", "");
    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    let fresh = cursor.next().await.unwrap().unwrap();
    assert_eq!(fresh.read_at_epoch_sec, 1_700_000_000);
    drop(cursor);
    // Wait for detached cache write to land.
    wait_cache_file(&cache_dir.path).await;
    clock.advance_secs(3600);
    fs.set_list_error("", FakeError::Unreachable);
    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    let stale = next_stale(&mut cursor).await;
    assert_eq!(stale.read_at_epoch_sec, 1_700_000_000);

    // Slow failure after stale content: a second stale snapshot explains why.
    fs.clear_list_error("");
    fs.set_list_error("", FakeError::Unreachable);
    fs.set_list_delay("", Duration::from_secs(2));
    let lists_before = fs.list_count();
    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    wait_until("fs.list_count() > lists_before", || {
        fs.list_count() > lists_before
    })
    .await;
    sleeping(&clock, Duration::from_millis(300)).await;
    sleeping(&clock, Duration::from_secs(2)).await;
    clock.advance(Duration::from_millis(300));
    let _ = next_stale(&mut cursor).await;
    clock.advance(Duration::from_secs(2));
    let second = cursor
        .next()
        .await
        .expect("refresh failure ended cursor without reason")
        .unwrap();
    assert!(second.stale);
    let value = serde_json::to_value(&second).unwrap();
    assert_eq!(value["refresh_error"], "offline");
    assert_eq!(second.entries[0].name, "old.mkv");
}

#[tokio::test]
async fn refresh_failure_reason_distinguishes_wrong_password_certificate_and_transient() {
    let _limit = time_limit();
    let cases = [
        (FakeError::Unauthorized, "wrong_password", ""),
        (
            FakeError::CertificateUntrusted,
            "certificate_changed",
            r#"{"trusted_cert_fingerprints":["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]}"#,
        ),
        (FakeError::Transient, "temporarily_unavailable", ""),
    ];
    for (index, (error, expected, options)) in cases.into_iter().enumerate() {
        let clock = FakeClock::new(1_700_000_000 + index as i64);
        let cache_dir = TempDir::new("stale-reason");
        let fs = FakeFs::new(Some(Arc::new(clock.clone())));
        fs.set_dir("", vec![make_file("old.mkv", "old.mkv", 1, None)]);
        let (manager, db, _) = manager_with(
            fs.clone(),
            &clock,
            MemorySecretStore::new(),
            SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
        );
        let id = add_webdav(&db, &format!("nas{index}"), options);
        let mut cursor = manager
            .open_folder(id, "", FolderQuery::default())
            .await
            .unwrap();
        let _ = cursor.next().await.unwrap().unwrap();
        drop(cursor);
        wait_cache_file(&cache_dir.path).await;
        fs.set_list_error("", error);
        fs.set_list_delay("", Duration::from_secs(2));
        let lists_before = fs.list_count();
        let mut cursor = manager
            .open_folder(id, "", FolderQuery::default())
            .await
            .unwrap();
        wait_until("fs.list_count() > lists_before", || {
            fs.list_count() > lists_before
        })
        .await;
        sleeping(&clock, Duration::from_millis(300)).await;
        sleeping(&clock, Duration::from_secs(2)).await;
        clock.advance(Duration::from_millis(300));
        let _ = next_stale(&mut cursor).await;
        clock.advance(Duration::from_secs(2));
        let second = cursor.next().await.unwrap().unwrap();
        let value = serde_json::to_value(&second).unwrap();
        assert_eq!(value["refresh_error"], expected, "case {index}");
    }
}

#[tokio::test]
async fn root_library_suggestions_follow_root_rules() {
    let _limit = time_limit();
    // Root name recognized as a library category: one selected root row.
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "Extras");
    fs.add_file("Extras", "extra.mkv", 1, None);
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
        "Movies",
        "https://nas.example/%E7%94%B5%E5%BD%B1/",
        "",
        None,
        &[],
    )
    .id;
    let suggestions = manager.suggest_folders(id).await.unwrap();
    assert_eq!(suggestions.items.len(), 1, "{suggestions:?}");
    let root = &suggestions.items[0];
    assert_eq!(root.path, "");
    assert!(root.selected);
    assert_eq!(root.kind, Some(FolderKind::Movie));
    let value = serde_json::to_value(root).unwrap();
    assert_eq!(value["is_root"], true);
    assert_eq!(root.subfolder_count, 1);
    assert_eq!(root.video_count, 0);

    // Root with direct videos and no categorized children: one selected root.
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_file("", "a.mkv", 1, None);
    fs.add_dir("", "Misc");
    fs.add_file("Misc", "x.srt", 1, None);
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_webdav(&db, "plain", "");
    let suggestions = manager.suggest_folders(id).await.unwrap();
    assert_eq!(suggestions.items.len(), 1, "{suggestions:?}");
    let root = &suggestions.items[0];
    assert_eq!(root.path, "");
    assert!(root.selected);
    assert_eq!(root.kind, Some(FolderKind::Auto));
    assert_eq!(root.video_count, 1);
    assert_eq!(root.subfolder_count, 1);
    assert_eq!(serde_json::to_value(root).unwrap()["is_root"], true);

    // At least 60% of inspected children hold videos: one selected root.
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    for index in 0..5 {
        let name = format!("Child{index}");
        fs.add_dir("", &name);
        if index < 3 {
            fs.add_file(&name, "movie.mkv", 1, None);
        }
    }
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_webdav(&db, "ratio", "");
    let suggestions = manager.suggest_folders(id).await.unwrap();
    assert_eq!(suggestions.items.len(), 1, "{suggestions:?}");
    let root = &suggestions.items[0];
    assert_eq!(root.path, "");
    assert!(root.selected);
    assert_eq!(root.kind, Some(FolderKind::Auto));
    assert_eq!(root.video_count, 0);
    assert_eq!(root.subfolder_count, 5);

    // otherwise: normal list followed by an unselected root row.
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "Movies");
    fs.add_file("", "loose.mkv", 1, None);
    fs.add_dir("", "Other");
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_webdav(&db, "mixed", "");
    let suggestions = manager.suggest_folders(id).await.unwrap();
    let root = suggestions
        .items
        .iter()
        .last()
        .expect("missing trailing root row");
    assert_eq!(root.path, "");
    assert!(!root.selected);
    assert_eq!(serde_json::to_value(root).unwrap()["is_root"], true);
    assert_eq!(root.subfolder_count, 2);
    assert_eq!(root.video_count, 1);
    assert!(suggestions.items.iter().any(|item| item.path == "Movies"));
}

#[tokio::test]
async fn root_library_selection_saves_only_one_root_rule() {
    let _limit = time_limit();
    let dir = TempDir::new("root-save");
    let clock = FakeClock::new(1_700_000_000);
    let db = memory_db();
    let factory = TestFactory::new();
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock),
        factory,
    );
    let connection = manager
        .connect(Draft::new(SourceKind::Local, dir.path.to_string_lossy()))
        .await
        .unwrap();
    let saved = connection
        .save(
            "Root",
            false,
            &[FolderSelection {
                path: String::new(),
                kind: FolderKind::Movie,
            }],
        )
        .await
        .unwrap();
    let rules = db.list_library_folders(saved.id).unwrap();
    assert_eq!(
        rules,
        vec![LibraryFolderRule {
            path: String::new(),
            included: true,
            kind: FolderKind::Movie,
        }]
    );
}

#[tokio::test]
async fn summarizer_marks_one_timed_out_folder_unreadable_and_draft_stops_after_two() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![]);
    fs.add_dir("", "slow");
    fs.set_list_error("slow", FakeError::Timeout);
    fs.add_dir("", "good");
    fs.add_file("good", "a.mkv", 1, None);
    let (manager, db, _) = manager_with(
        fs.clone(),
        &clock,
        MemorySecretStore::new(),
        SourceManagerConfig::default(),
    );
    let id = add_webdav(&db, "nas", "");
    let mut listing = manager.file_system(id).list("").await.unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());
    let mut summarizer = manager
        .summarize(id, vec!["slow".into(), "good".into()])
        .await
        .unwrap();
    let slow = summarizer.next().await.unwrap().unwrap();
    assert_eq!(slow.path, "slow");
    assert!(slow.unreadable);
    let good = summarizer.next().await.unwrap().unwrap();
    assert_eq!(good.path, "good");
    assert_eq!(good.video_count, 1);

    // Draft has no status to consult: two consecutive network failures stop.
    let server = start_plain(Arc::new(|request: RawRequest| {
        if request.method == "PROPFIND" && (request.path() == "/dav/" || request.path() == "/dav") {
            TestResponse::status(
                207,
                r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#,
            )
        } else {
            TestResponse::Close
        }
    }))
    .await;
    let db2 = memory_db();
    let manager2 = SourceManager::new(
        Arc::clone(&db2),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(FakeClock::new(1_700_000_000)),
    );
    let draft = manager2
        .connect(Draft::new(
            SourceKind::Webdav,
            format!("http://{}/dav", server.addr),
        ))
        .await
        .unwrap();
    let mut summarizer = draft.summarize(vec!["a".into(), "b".into()]).await;
    let first = summarizer.next().await.unwrap().unwrap();
    assert_eq!(first.path, "a");
    assert!(first.unreadable);
    let second = summarizer.next().await.unwrap();
    assert!(second.is_err(), "{second:?}");
}

struct BlockingLoadStore {
    inner: Arc<MemorySecretStore>,
    block: AtomicBool,
    started: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl SecretStore for BlockingLoadStore {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError> {
        if self.block.swap(false, Ordering::SeqCst) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
        self.inner.load(reference)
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connection_update_validates_outside_modify_lock() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let server = start_plain(make_webdav_handler(
        ServerAuth::AnyBasic {
            user: "alice".into(),
            passwords: vec!["old".into(), "new".into()],
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
    let store = Arc::new(BlockingLoadStore {
        inner: MemorySecretStore::new(),
        block: AtomicBool::new(true),
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(Some(release_rx)),
    });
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
    let update = tokio::spawn({
        let manager = Arc::clone(&manager);
        let id = source.id;
        async move {
            manager
                .update_connection(
                    id,
                    ConnectionUpdate {
                        username: Some("alice".into()),
                        ..Default::default()
                    },
                )
                .await
        }
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    let renamed = tokio::time::timeout(WAIT, manager.rename_source(source.id, "Renamed")).await;
    release_tx.send(()).unwrap();
    let renamed = renamed
        .expect("rename waited for connection validation")
        .unwrap();
    assert_eq!(renamed.name, "Renamed");
    let updated = update.await.unwrap().unwrap();
    assert_eq!(updated.name, "Renamed");
    let current = db.get_source(source.id).unwrap().unwrap();
    assert_eq!(current.name, "Renamed");
}

#[test]
fn smb_address_splits_domain_user_and_share_case_is_ignored() {
    let parsed =
        SourceAddress::parse(SourceKind::Smb, "smb://WORKGROUP;alice:pw@nas/Share").unwrap();
    assert_eq!(parsed.username.as_deref(), Some("alice"));
    assert_eq!(parsed.domain.as_deref(), Some("WORKGROUP"));
    let upper = SourceAddress::parse(SourceKind::Smb, "smb://nas/Movies").unwrap();
    let lower = SourceAddress::parse(SourceKind::Smb, "smb://nas/movies").unwrap();
    assert_eq!(upper.canonical, lower.canonical);
}

struct FailingDeleteStore {
    entries: Mutex<HashMap<String, Secret>>,
    fail_ref: String,
}

impl SecretStore for FailingDeleteStore {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError> {
        Ok(self.entries.lock().unwrap().get(reference).cloned())
    }
    fn save(&self, reference: &str, secret: &Secret) -> Result<(), SecretStoreError> {
        self.entries
            .lock()
            .unwrap()
            .insert(reference.to_string(), secret.clone());
        Ok(())
    }
    fn delete(&self, reference: &str) -> Result<(), SecretStoreError> {
        if reference == self.fail_ref {
            return Err(SecretStoreError::Unavailable);
        }
        self.entries.lock().unwrap().remove(reference);
        Ok(())
    }
    fn list(&self) -> Result<Vec<String>, SecretStoreError> {
        let mut keys = vec![self.fail_ref.clone()];
        let mut rest: Vec<String> = self
            .entries
            .lock()
            .unwrap()
            .keys()
            .filter(|key| **key != self.fail_ref)
            .cloned()
            .collect();
        rest.sort();
        keys.extend(rest);
        Ok(keys)
    }
}

#[tokio::test]
async fn orphan_cleanup_continues_past_one_failed_delete() {
    let _limit = time_limit();
    let store = Arc::new(FailingDeleteStore {
        entries: Mutex::new(HashMap::new()),
        fail_ref: "velox.source.a-fail".into(),
    });
    store
        .save("velox.source.a-fail", &Secret::new("x"))
        .unwrap();
    store.save("velox.source.b", &Secret::new("y")).unwrap();
    store.save("velox.source.c", &Secret::new("z")).unwrap();
    let db = memory_db();
    let clock = FakeClock::new(1_700_000_000);
    let factory = TestFactory::new();
    factory.set_default(FakeFs::new(Some(Arc::new(clock.clone()))));
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        store.clone(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock),
        factory,
    );
    let _ = manager.clean_orphan_secrets().await;
    let entries = store.entries.lock().unwrap();
    assert!(!entries.contains_key("velox.source.b"));
    assert!(!entries.contains_key("velox.source.c"));
    assert!(entries.contains_key("velox.source.a-fail"));
}
