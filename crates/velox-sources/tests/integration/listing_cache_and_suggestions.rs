use crate::common;

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use common::*;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use velox_model::library::{ScannedFile, SourceKind};
use velox_protocol::source::BoxFuture;
use velox_protocol::{DirEntries, DirEntry, FileSystem, MediaSource, ProtocolError};
use velox_sources::*;
use velox_storage::VeloxDatabase;

fn manager_with_fs(
    fs: Arc<FakeFs>,
    clock: &FakeClock,
    cache: Option<&TempDir>,
    secrets: Arc<dyn SecretStore>,
) -> (Arc<SourceManager>, Arc<VeloxDatabase>, Arc<TestFactory>) {
    let db = memory_db();
    let factory = TestFactory::new();
    factory.set_default(fs);
    let mut config = SourceManagerConfig::default();
    if let Some(cache) = cache {
        config = config.with_cache_dir(&cache.path);
    }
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

fn add_source_fake(db: &VeloxDatabase, name: &str) -> u64 {
    add_source(
        db,
        SourceKind::Webdav,
        name,
        &format!("https://{name}.example/dav/"),
        "",
        None,
        &[],
    )
    .id
}

async fn wait_for_cache_file(dir: &std::path::Path) {
    let deadline = std::time::Instant::now() + WAIT;
    while std::time::Instant::now() < deadline {
        let found = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten().any(|entry| {
                    let path = entry.path();
                    if path.is_dir() {
                        std::fs::read_dir(path)
                            .map(|inner| inner.flatten().next().is_some())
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
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("cache file not written");
}

#[tokio::test]
async fn cache_stores_raw_entries_and_rerenders_query_and_db_metadata() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let cache_dir = TempDir::new("raw-cache");
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir(
        "",
        vec![
            make_file("a.mkv", "a.mkv", 100, Some(10)),
            make_file("b.mkv", "b.mkv", 300, Some(20)),
            make_file("poster.jpg", "poster.jpg", 1, Some(30)),
        ],
    );
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, Some(&cache_dir), secrets);
    let id = add_source_fake(&db, "nas");
    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    let fresh = cursor.next().await.unwrap().unwrap();
    assert_eq!(fresh.entries.len(), 2);
    drop(cursor);
    wait_for_cache_file(&cache_dir.path).await;

    // New DB metadata appears in offline stale snapshots.
    let file_id = db.register_file(id, "a.mkv").unwrap();
    let scan = db.begin_scan(id).unwrap();
    db.write_scan_batch(
        scan.id,
        &[ScannedFile {
            locator: "a.mkv".into(),
            size_bytes: 100,
            modified_at_epoch_sec: Some(10),
            etag: None,
        }],
    )
    .unwrap();
    db.finish_scan(scan.id, true, &[]).unwrap();
    db.save_play_state(file_id, 1000, 5000, false, 1_700_000_000)
        .unwrap();

    fs.set_list_error("", FakeError::Unreachable);
    let mut cursor = manager
        .open_folder(
            id,
            "",
            FolderQuery {
                sort: FolderSort::Size,
                descending: true,
                show_all: true,
            },
        )
        .await
        .unwrap();
    let stale = next_stale(&mut cursor).await;
    let names: Vec<&str> = stale.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["b.mkv", "a.mkv", "poster.jpg"]);
    let a = stale.entries.iter().find(|e| e.name == "a.mkv").unwrap();
    assert_eq!(a.file_id, Some(file_id));
    assert!(a.progress.is_some());
    let poster = stale
        .entries
        .iter()
        .find(|e| e.name == "poster.jpg")
        .unwrap();
    assert_eq!(poster.category, Some(FileCategory::Photo));

    // Old cache format versions are treated as a miss and removed.
    let digest = Sha256::digest(b"");
    let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let cache_file = cache_dir.path.join(id.to_string()).join(&hash);
    std::fs::write(&cache_file, br#"{"version":1,"path":"","entries":[]}"#).unwrap();
    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    assert_eq!(
        cursor.next().await.unwrap().unwrap_err(),
        SourceError::Offline
    );
    assert!(!cache_file.exists());

    // Huge folders (>4MB) are not cached and do not keep stale old content.
    let huge_dir = TempDir::new("cache-huge");
    let cache = DirectoryCache::new(&huge_dir.path);
    let small = vec![make_file("small.mkv", "small.mkv", 1, None)];
    cache.store_raw(9, "", &small, false).await.unwrap();
    assert_eq!(cache.entry_count(), 1);
    let long = "x".repeat(120);
    let huge: Vec<DirEntry> = (0..40_000)
        .map(|index| {
            make_file(
                &format!("{long}{index}.mkv"),
                &format!("{long}{index}.mkv"),
                1,
                None,
            )
        })
        .collect();
    cache.store_raw(9, "", &huge, false).await.unwrap();
    assert!(cache.load_raw(9, "").await.is_none());
    assert_eq!(cache.entry_count(), 0);
}

#[tokio::test]
async fn stale_snapshot_is_not_replaced_by_partial_listing() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let cache_dir = TempDir::new("partial-cache");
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
    let id = add_source_fake(&db, "nas");
    let mut cursor = manager1
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    assert!(cursor.next().await.unwrap().unwrap().complete);
    drop(cursor);
    wait_for_cache_file(&cache_dir.path).await;

    type BatchReceiver = mpsc::Receiver<Result<Vec<DirEntry>, ProtocolError>>;
    struct StreamingFs {
        rx: std::sync::Mutex<Option<BatchReceiver>>,
    }
    impl FileSystem for StreamingFs {
        fn list<'a>(&'a self, _path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
            Box::pin(async move {
                let rx = self.rx.lock().unwrap().take().unwrap();
                Ok(DirEntries::from_receiver(rx, Arc::new(AtomicU64::new(0))))
            })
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

    let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(4);
    let streaming: Arc<dyn FileSystem> = Arc::new(StreamingFs {
        rx: std::sync::Mutex::new(Some(rx)),
    });
    let factory2 = TestFactory::new();
    factory2.set_default(streaming);
    let clock2 = FakeClock::new(1_700_000_000);
    let manager2 = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
        Arc::new(clock2.clone()),
        factory2,
    );
    let mut cursor = manager2
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    sleeping(&clock2, Duration::from_millis(300)).await;
    clock2.advance(Duration::from_millis(300));
    let stale = next_stale(&mut cursor).await;
    assert_eq!(stale.entries[0].name, "old.mkv");

    tx.send(Ok(vec![make_file("new1.mkv", "new1.mkv", 1, None)]))
        .await
        .unwrap();
    // Absence check: the partial result must not reach the cursor.
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(80), cursor.next())
            .await
            .is_err(),
        "partial result replaced stale content"
    );
    tx.send(Ok(vec![make_file("new2.mkv", "new2.mkv", 1, None)]))
        .await
        .unwrap();
    drop(tx);
    let final_snapshot = tokio::time::timeout(WAIT, async {
        loop {
            let snapshot = cursor.next().await.unwrap().unwrap();
            if snapshot.complete {
                break snapshot;
            }
        }
    })
    .await
    .unwrap();
    let names: Vec<&str> = final_snapshot
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, vec!["new1.mkv", "new2.mkv"]);
}

#[tokio::test]
async fn missing_folder_returns_not_found_and_deletes_cached_entry() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let cache_dir = TempDir::new("missing-cache");
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "movies");
    fs.add_file("movies", "a.mkv", 1, None);
    let (manager, db, _) = manager_with_fs(
        fs.clone(),
        &clock,
        Some(&cache_dir),
        MemorySecretStore::new(),
    );
    let id = add_source_fake(&db, "nas");
    let mut cursor = manager
        .open_folder(id, "movies", FolderQuery::default())
        .await
        .unwrap();
    assert!(cursor.next().await.unwrap().unwrap().complete);
    drop(cursor);
    wait_for_cache_file(&cache_dir.path).await;

    fs.set_list_error("movies", FakeError::NotFound);
    let mut cursor = manager
        .open_folder(id, "movies", FolderQuery::default())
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
    let cache = DirectoryCache::new(&cache_dir.path);
    assert!(cache.load_raw(id, "movies").await.is_none());
}

#[tokio::test]
async fn dot_symlinks_and_special_files_are_never_videos() {
    let _limit = time_limit();
    use velox_protocol::{DirEntry, EntryKind};
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    let mut entries = vec![
        make_file("movie.mkv", "movie.mkv", 1, None),
        make_file("._movie.mkv", "._movie.mkv", 1, None),
        DirEntry {
            name: "link.mkv".into(),
            path: "link.mkv".into(),
            kind: EntryKind::File,
            size: Some(1),
            modified: None,
            etag: None,
            hidden: None,
            symlink: true,
        },
        DirEntry {
            name: "special.mkv".into(),
            path: "special.mkv".into(),
            kind: EntryKind::Other,
            size: None,
            modified: None,
            etag: None,
            hidden: None,
            symlink: false,
        },
    ];
    entries.push(make_dir("folder", "folder", None));
    fs.set_dir("", entries);
    fs.add_file("folder", "._fork.mkv", 1, None);
    fs.add_file("folder", "sub.mkv", 1, None);
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, MemorySecretStore::new());
    let id = add_source_fake(&db, "nas");

    let mut cursor = manager
        .open_folder(id, "", FolderQuery::default())
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    let names: Vec<&str> = snapshot.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["folder", "movie.mkv"]);
    assert_eq!(snapshot.hidden_other_count, 2);
    let video = snapshot
        .entries
        .iter()
        .find(|e| e.name == "movie.mkv")
        .unwrap();
    assert_eq!(video.category, Some(FileCategory::Video));

    let mut cursor = manager
        .open_folder(
            id,
            "",
            FolderQuery {
                show_all: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let all = cursor.next().await.unwrap().unwrap();
    assert!(!all.entries.iter().any(|e| e.name == "._movie.mkv"));
    let link = all.entries.iter().find(|e| e.name == "link.mkv").unwrap();
    assert_eq!(link.category, Some(FileCategory::Other));
    let special = all
        .entries
        .iter()
        .find(|e| e.name == "special.mkv")
        .unwrap();
    assert_eq!(special.category, Some(FileCategory::Other));

    let mut summarizer = manager
        .summarize(id, vec![String::new(), "folder".into()])
        .await
        .unwrap();
    let root = summarizer.next().await.unwrap().unwrap();
    assert_eq!(root.video_count, 1);
    assert_eq!(root.other_count, 0);
    let folder = summarizer.next().await.unwrap().unwrap();
    assert_eq!(folder.video_count, 1);

    let dot = make_file("._x.mkv", "._x.mkv", 1, None);
    let link = DirEntry {
        name: "l.mkv".into(),
        path: "l.mkv".into(),
        kind: EntryKind::File,
        size: Some(1),
        modified: None,
        etag: None,
        hidden: None,
        symlink: true,
    };
    let special = DirEntry {
        name: "s.mkv".into(),
        path: "s.mkv".into(),
        kind: EntryKind::Other,
        size: None,
        modified: None,
        etag: None,
        hidden: None,
        symlink: false,
    };
    assert!(!velox_scan::media::is_video_entry(&dot));
    assert!(!velox_scan::media::is_video_entry(&link));
    assert!(!velox_scan::media::is_video_entry(&special));
    assert!(velox_scan::media::is_video_entry(&make_file(
        "ok.mkv", "ok.mkv", 1, None
    )));
}

#[tokio::test]
async fn folder_reader_truncates_at_fifty_thousand_visible_and_two_hundred_thousand_raw() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    let entries: Vec<DirEntry> = (0..50_005)
        .map(|index| make_file(&format!("v{index}.mkv"), &format!("v{index}.mkv"), 1, None))
        .collect();
    fs.set_dir("many", entries);
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, MemorySecretStore::new());
    let id = add_source_fake(&db, "nas");
    let mut cursor = manager
        .open_folder(id, "many", FolderQuery::default())
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    assert_eq!(snapshot.entries.len(), 50_000);
    assert!(snapshot.truncated);
    drop(cursor);

    struct GeneratorFs {
        target: usize,
    }
    impl FileSystem for GeneratorFs {
        fn list<'a>(&'a self, _path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
            let target = self.target;
            Box::pin(async move {
                let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(4);
                let skipped = Arc::new(AtomicU64::new(0));
                let handle = tokio::spawn(async move {
                    let mut index = 0usize;
                    while index < target {
                        let end = (index + 1000).min(target);
                        let batch: Vec<DirEntry> = (index..end)
                            .map(|i| make_file(&format!("f{i}.txt"), &format!("f{i}.txt"), 1, None))
                            .collect();
                        if tx.send(Ok(batch)).await.is_err() {
                            return;
                        }
                        index = end;
                    }
                });
                Ok(DirEntries::new(
                    rx,
                    skipped,
                    handle,
                    tokio_util::sync::CancellationToken::new(),
                ))
            })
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
    let db2 = memory_db();
    let factory2 = TestFactory::new();
    factory2.set_default(Arc::new(GeneratorFs { target: 200_500 }));
    let manager2 = SourceManager::with_factory(
        Arc::clone(&db2),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(FakeClock::new(1_700_000_000)),
        factory2,
    );
    let id2 = add_source_fake(&db2, "gen");
    let mut cursor = manager2
        .open_folder(id2, "", FolderQuery::default())
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    assert!(snapshot.truncated);
    assert!(snapshot.entries.is_empty());
    assert!(snapshot.hidden_other_count >= 200_000);
}

#[tokio::test]
async fn pending_cache_write_blocks_load_until_finished_and_no_tasks_leak() {
    let _limit = time_limit();
    let pending_dir = TempDir::new("pending-cache");
    let cache = DirectoryCache::new(&pending_dir.path);
    let guard = cache.begin_write(1, "");
    let load = tokio::spawn({
        let cache = Arc::clone(&cache);
        async move { cache.load_raw(1, "").await }
    });
    // Absence check: the load must still be waiting for the write.
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!load.is_finished());
    drop(guard);
    let value = tokio::time::timeout(WAIT, load).await.unwrap().unwrap();
    assert!(value.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_cursors_leaves_no_tasks_behind() {
    let _limit = time_limit();
    let baseline = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let cache_dir = TempDir::new("task-cache");
    let (manager, db, _) = manager_with_fs(fs, &clock, Some(&cache_dir), MemorySecretStore::new());
    let id = add_source_fake(&db, "nas");
    for _ in 0..50 {
        let cursor = manager
            .open_folder(id, "", FolderQuery::default())
            .await
            .unwrap();
        drop(cursor);
    }
    drop(manager);
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        if tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
            <= baseline
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "tasks leaked: {} > {baseline}",
            tokio::runtime::Handle::current()
                .metrics()
                .num_alive_tasks()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn suggest_fs_manager(fs: Arc<FakeFs>, clock: &FakeClock) -> (Arc<SourceManager>, u64) {
    let (manager, db, _) = manager_with_fs(fs, clock, None, MemorySecretStore::new());
    let id = add_source_fake(&db, "nas");
    (manager, id)
}

#[tokio::test]
async fn suggest_is_breadth_first_lists_unknown_counts_and_keeps_download_folder() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "下载");
    for index in 0..40 {
        let name = format!("单部{index}");
        fs.add_dir("下载", &name);
        let path = format!("下载/{name}");
        fs.add_file(&path, "ep.mkv", 1, None);
    }
    fs.add_dir("", "电影");
    fs.add_file("电影", "a.mkv", 1, None);
    let (manager, id) = suggest_fs_manager(fs.clone(), &clock);
    let suggestions = manager.suggest_folders(id).await.unwrap();
    assert!(suggestions.items.iter().any(|item| item.path == "电影"
        && item.selected
        && item.kind == Some(velox_model::library::FolderKind::Movie)));
    let download = suggestions
        .items
        .iter()
        .find(|item| item.path == "下载")
        .expect("download folder itself must be listed");
    assert!(!download.selected);
    assert!(!suggestions
        .items
        .iter()
        .any(|item| item.path.starts_with("下载/")));
    assert!(!suggestions.complete);

    let clock2 = FakeClock::new(1_700_000_000);
    let fs2 = FakeFs::new(Some(Arc::new(clock2.clone())));
    for index in 0..50 {
        fs2.add_dir("", &format!("folder{index}"));
    }
    let (manager2, id2) = suggest_fs_manager(fs2.clone(), &clock2);
    let suggestions = manager2.suggest_folders(id2).await.unwrap();
    assert_eq!(suggestions.items.len(), 51);
    assert!(suggestions.items.last().unwrap().is_root);
    assert!(!suggestions.complete);
    assert!(suggestions
        .items
        .iter()
        .filter(|item| !item.is_root)
        .any(|item| !item.counts_known));
    assert!(suggestions
        .items
        .iter()
        .filter(|item| !item.is_root)
        .all(|item| !item.selected));
    assert_eq!(fs2.list_count(), 40);
}

#[tokio::test]
async fn suggest_uses_at_most_four_concurrent_list_requests() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    for index in 0..8 {
        let name = format!("folder{index}");
        fs.add_dir("", &name);
        if index < 3 {
            fs.add_file(&name, "x.mkv", 1, None);
        }
    }
    for index in 0..8 {
        fs.set_list_delay(&format!("folder{index}"), Duration::from_secs(1));
    }
    let (manager, id) = suggest_fs_manager(fs.clone(), &clock);
    let task = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.suggest_folders(id).await }
    });
    wait_until("fs.max_active_lists() == 4", || fs.max_active_lists() == 4).await;
    assert!(fs.max_active_lists() <= 4);
    sleeping_n(&clock, Duration::from_secs(1), 4).await;
    clock.advance_secs(1);
    wait_until("fs.max_active_lists() > 0 && fs.list_count() >= 9", || {
        fs.max_active_lists() > 0 && fs.list_count() >= 9
    })
    .await;
    sleeping_n(&clock, Duration::from_secs(1), 4).await;
    clock.advance_secs(1);
    let suggestions = task.await.unwrap().unwrap();
    assert!(fs.max_active_lists() <= 4);
    assert!(suggestions.complete);
    assert_eq!(suggestions.items.len(), 9);
    assert!(suggestions.items.last().unwrap().is_root);
}

#[tokio::test]
async fn suggest_vocabulary_and_english_word_boundaries() {
    let _limit = time_limit();
    let cases: Vec<(&str, Option<velox_model::library::FolderKind>, bool)> = vec![
        ("国产剧", Some(velox_model::library::FolderKind::Show), true),
        ("港剧", Some(velox_model::library::FolderKind::Show), true),
        ("台剧", Some(velox_model::library::FolderKind::Show), true),
        ("泰剧", Some(velox_model::library::FolderKind::Show), true),
        ("短剧", Some(velox_model::library::FolderKind::Show), true),
        ("综艺", Some(velox_model::library::FolderKind::Show), true),
        ("真人秀", Some(velox_model::library::FolderKind::Show), true),
        ("纪录片", Some(velox_model::library::FolderKind::Auto), true),
        ("番组", Some(velox_model::library::FolderKind::Auto), true),
        ("新番", Some(velox_model::library::FolderKind::Auto), true),
        ("電影", Some(velox_model::library::FolderKind::Movie), true),
        ("電視劇", Some(velox_model::library::FolderKind::Show), true),
        ("劇集", Some(velox_model::library::FolderKind::Show), true),
        ("動畫", Some(velox_model::library::FolderKind::Auto), true),
        ("動漫", Some(velox_model::library::FolderKind::Auto), true),
        ("照片", None, false),
        ("音樂", None, false),
        ("備份", None, false),
        ("映画", Some(velox_model::library::FolderKind::Movie), true),
        ("アニメ", Some(velox_model::library::FolderKind::Auto), true),
        ("ドラマ", Some(velox_model::library::FolderKind::Show), true),
        ("写真", None, false),
        ("音楽", None, false),
        (
            "documentary",
            Some(velox_model::library::FolderKind::Auto),
            true,
        ),
        (
            "documentaries",
            Some(velox_model::library::FolderKind::Auto),
            true,
        ),
        (
            "variety",
            Some(velox_model::library::FolderKind::Show),
            true,
        ),
        (
            "tv series",
            Some(velox_model::library::FolderKind::Show),
            true,
        ),
        ("sitcom", Some(velox_model::library::FolderKind::Show), true),
        (
            "movies",
            Some(velox_model::library::FolderKind::Movie),
            true,
        ),
        ("film", Some(velox_model::library::FolderKind::Movie), true),
        ("filmmaker", None, false),
        ("varietypack", None, false),
        ("documentaryish", None, false),
        ("sitcoms", None, false),
    ];
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    for (name, _, _) in &cases {
        fs.add_dir("", name);
    }
    let (manager, id) = suggest_fs_manager(fs, &clock);
    let suggestions = manager.suggest_folders(id).await.unwrap();
    for (name, kind, selected) in cases {
        let item = suggestions
            .items
            .iter()
            .find(|item| item.name == name)
            .unwrap_or_else(|| panic!("missing suggestion {name}"));
        assert_eq!(item.kind, kind, "kind for {name}");
        assert_eq!(item.selected, selected, "selected for {name}");
    }
}

#[tokio::test]
async fn summaries_continue_after_single_unreadable_folder_and_stop_on_offline() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "bad");
    fs.set_list_error("bad", FakeError::NotFound);
    fs.add_dir("", "good");
    fs.add_file("good", "a.mkv", 1, None);
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, MemorySecretStore::new());
    let id = add_source_fake(&db, "nas");
    let mut summarizer = manager
        .summarize(id, vec!["bad".into(), "good".into()])
        .await
        .unwrap();
    let bad = summarizer.next().await.unwrap().unwrap();
    assert_eq!(bad.path, "bad");
    assert!(bad.unreadable);
    assert!(!bad.locked);
    let good = summarizer.next().await.unwrap().unwrap();
    assert_eq!(good.path, "good");
    assert_eq!(good.video_count, 1);
    assert!(summarizer.next().await.is_none());

    fs.add_dir("", "offline");
    fs.set_list_error("offline", FakeError::Unreachable);
    fs.set_check_error(Some(FakeError::Unreachable));
    clock.advance_secs(3);
    let mut summarizer = manager
        .summarize(id, vec!["offline".into(), "good".into()])
        .await
        .unwrap();
    assert_eq!(
        summarizer.next().await.unwrap().unwrap_err(),
        SourceError::Offline
    );
    assert!(summarizer.next().await.is_none());
}

/// Search finds what a visit showed, once the record has been written.
async fn wait_for_search(db: &Arc<VeloxDatabase>, text: &str, expected: &[&str]) {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let query = velox_model::library::SearchQuery {
            text: text.to_string(),
            scope: None,
            limit: 20,
        };
        let found: Vec<String> = db
            .search(db.begin_search(), &query)
            .expect("search")
            .files
            .items
            .into_iter()
            .map(|file| file.path)
            .collect();
        if found == expected {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "found {found:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn a_browsed_folder_is_found_by_search_until_it_is_gone() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir(
        "movies",
        vec![
            make_file("harbor.mkv", "movies/harbor.mkv", 100, Some(10)),
            make_file("harbor.jpg", "movies/harbor.jpg", 5, Some(10)),
            make_file(".harbor.mkv", "movies/.harbor.mkv", 5, Some(10)),
        ],
    );
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, MemorySecretStore::new());
    let id = add_source_fake(&db, "browse-search");

    let mut cursor = manager
        .open_folder(id, "movies", FolderQuery::default())
        .await
        .expect("open");
    while cursor.next().await.is_some() {}
    wait_for_search(&db, "harbor", &["movies/harbor.mkv"]).await;

    fs.set_list_error("movies", FakeError::NotFound);
    let mut cursor = manager
        .open_folder(id, "movies", FolderQuery::default())
        .await
        .expect("open");
    while cursor.next().await.is_some() {}
    wait_for_search(&db, "harbor", &[]).await;
}

#[tokio::test]
async fn folder_entries_answers_from_the_kept_listing_unless_the_file_is_not_in_it() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_file("films", "harbor.mkv", 100, Some(10));
    let cache = TempDir::new("folder-entries");
    let (manager, db, _) =
        manager_with_fs(fs.clone(), &clock, Some(&cache), MemorySecretStore::new());
    let id = add_source_fake(&db, "kept");

    let mut cursor = manager
        .open_folder(id, "films", FolderQuery::default())
        .await
        .expect("open");
    while cursor.next().await.is_some() {}
    wait_for_cache_file(&cache.path).await;

    let names = |entries: Vec<DirEntry>| {
        entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>()
    };
    let listed = fs.list_count();
    let kept = manager
        .folder_entries(id, "films", Some("harbor.mkv"))
        .await
        .unwrap();
    assert_eq!(names(kept), ["harbor.mkv"]);
    assert_eq!(fs.list_count(), listed, "the kept listing is enough");

    fs.add_file("films", "new.mkv", 100, Some(10));
    let fresh = manager
        .folder_entries(id, "films", Some("new.mkv"))
        .await
        .unwrap();
    assert!(names(fresh).contains(&"new.mkv".to_string()));
    assert_eq!(fs.list_count(), listed + 1, "one listing, to find the file");
}
