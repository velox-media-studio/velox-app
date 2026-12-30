mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use sha2::{Digest, Sha256};
use velox_model::library::{FolderKind, LibraryFolderRule, SourceKind};
use velox_protocol::{DirEntry, EntryKind};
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

fn add_webdav_source(db: &VeloxDatabase, options: &str) -> u64 {
    add_source(
        db,
        SourceKind::Webdav,
        "Fake",
        "https://fake.example/dav/",
        options,
        None,
        &[],
    )
    .id
}

#[tokio::test]
async fn snapshot_filters_counts_hides_system_and_merges_db_metadata() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir(
        "",
        vec![
            make_dir("电影", "电影", Some(100)),
            make_dir("@eaDir", "@eaDir", Some(100)),
            make_file("Movie.10.mkv", "Movie.10.mkv", 2000, Some(200)),
            make_file("Movie.2.mkv", "Movie.2.mkv", 1000, Some(300)),
            make_file("poster.jpg", "poster.jpg", 10, Some(100)),
            make_file("sub.srt", "sub.srt", 5, Some(100)),
            make_file("readme.txt", "readme.txt", 7, Some(100)),
        ],
    );
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, secrets);
    let source_id = add_webdav_source(&db, "");
    // Insert DB metadata for one file.
    let file_id = db.register_file(source_id, "Movie.2.mkv").unwrap();
    let scan = db.begin_scan(source_id).unwrap();
    let _ = file_id;
    db.write_scan_batch(
        scan.id,
        &[velox_model::library::ScannedFile {
            locator: "Movie.2.mkv".into(),
            size_bytes: 1000,
            modified_at_epoch_sec: Some(300),
            etag: None,
        }],
    )
    .unwrap();
    let _ = db.write_file_probe(
        file_id,
        &velox_model::library::FileProbe {
            duration_ms: Some(123_000),
            width: None,
            height: None,
            video_codec: None,
            hdr_format: None,
            audio_codec: None,
            audio_channels: None,
            bit_rate_bps: None,
            has_atmos: false,
            tracks: Vec::new(),
        },
    );
    let _ = scan;

    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    assert!(snapshot.complete);
    assert!(!snapshot.stale);
    assert_eq!(snapshot.hidden_other_count, 3);
    let names: Vec<&str> = snapshot.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["电影", "Movie.2.mkv", "Movie.10.mkv"]);
    assert!(!names.contains(&"@eaDir"));
    let movie = snapshot
        .entries
        .iter()
        .find(|e| e.name == "Movie.2.mkv")
        .unwrap();
    assert_eq!(movie.category, Some(FileCategory::Video));
    assert_eq!(movie.file_id, Some(file_id));
    assert_eq!(movie.duration_ms, Some(123_000));
    let folder = snapshot.entries.iter().find(|e| e.name == "电影").unwrap();
    assert!(folder.is_folder);
    assert_eq!(folder.in_library, Some(true));
    assert_eq!(folder.folder_kind, Some(FolderKind::Auto));

    // show_all reveals subtitles/photos/other and clears hidden count.
    let mut cursor = manager
        .open_folder(
            source_id,
            "",
            FolderQuery {
                show_all: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let all = cursor.next().await.unwrap().unwrap();
    assert_eq!(all.hidden_other_count, 0);
    assert!(all
        .entries
        .iter()
        .any(|e| e.name == "poster.jpg" && e.category == Some(FileCategory::Photo)));
    assert!(all
        .entries
        .iter()
        .any(|e| e.name == "sub.srt" && e.category == Some(FileCategory::Subtitle)));
}

#[tokio::test]
async fn sorting_folders_first_numeric_case_pinyin_and_directions() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    let mut entries = vec![
        make_file("ep10.mkv", "ep10.mkv", 100, Some(2)),
        make_file("ep2.mkv", "ep2.mkv", 300, Some(1)),
        make_file("Beta.mkv", "Beta.mkv", 200, Some(3)),
        make_file("alpha.mkv", "alpha.mkv", 400, Some(4)),
        make_file("中国.mkv", "中国.mkv", 50, Some(5)),
        make_file("北京.mkv", "北京.mkv", 60, Some(6)),
    ];
    entries.push(make_dir("zzz", "zzz", Some(9)));
    fs.set_dir("", entries);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs, &clock, None, secrets);
    let source_id = add_webdav_source(&db, "");
    let mut cursor = manager
        .open_folder(
            source_id,
            "",
            FolderQuery {
                sort: FolderSort::Name,
                descending: false,
                show_all: false,
            },
        )
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    let names: Vec<&str> = snapshot.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names[0], "zzz");
    let files = &names[1..];
    assert_eq!(
        files,
        vec![
            "alpha.mkv",
            "北京.mkv",
            "Beta.mkv",
            "ep2.mkv",
            "ep10.mkv",
            "中国.mkv"
        ]
    );
    // Pinyin: Beijing before Zhongguo; case-insensitive alpha before Beta.
    let beta = files.iter().position(|n| *n == "Beta.mkv").unwrap();
    let alpha = files.iter().position(|n| *n == "alpha.mkv").unwrap();
    assert!(alpha < beta);

    // Descending keeps folder first.
    let mut cursor = manager
        .open_folder(
            source_id,
            "",
            FolderQuery {
                sort: FolderSort::Name,
                descending: true,
                show_all: false,
            },
        )
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    assert!(snapshot.entries[0].is_folder);

    // Size ascending sorts by numeric size.
    let mut cursor = manager
        .open_folder(
            source_id,
            "",
            FolderQuery {
                sort: FolderSort::Size,
                descending: false,
                show_all: false,
            },
        )
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    let sizes: Vec<u64> = snapshot
        .entries
        .iter()
        .filter(|e| !e.is_folder)
        .map(|e| e.size_bytes.unwrap())
        .collect();
    assert!(sizes.windows(2).all(|w| w[0] <= w[1]));
}

#[tokio::test]
async fn slow_listing_streams_partial_then_final_and_drop_cancels() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    fs.set_list_delay("", Duration::from_secs(2));
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, secrets);
    let source_id = add_webdav_source(&db, "");
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let poll = async {
        for _ in 0..100 {
            if fs.list_count() > 0 {
                return;
            }
            tokio::task::yield_now().await;
        }
    };
    poll.await;
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    // Advance past 300ms: a partial snapshot arrives.
    clock.advance(Duration::from_millis(400));
    let first = cursor.next().await.unwrap().unwrap();
    assert!(!first.complete);
    // Advance past the list delay: final snapshot completes.
    clock.advance(Duration::from_secs(2));
    let mut final_snapshot = None;
    while let Some(item) = cursor.next().await {
        let snapshot = item.unwrap();
        if snapshot.complete {
            final_snapshot = Some(snapshot);
            break;
        }
    }
    let final_snapshot = final_snapshot.unwrap();
    assert_eq!(final_snapshot.entries.len(), 1);
    assert!(!final_snapshot.stale);

    // Dropping a cursor cancels an outstanding list request.
    let before = fs.list_dropped();
    fs.set_list_delay("", Duration::from_secs(30));
    let list_before = fs.list_count();
    let cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    for _ in 0..100 {
        if fs.list_count() > list_before {
            break;
        }
        tokio::task::yield_now().await;
    }
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    drop(cursor);
    for _ in 0..100 {
        if fs.list_dropped() > before {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        fs.list_dropped() > before,
        "dropping cursor must cancel list"
    );
}

#[tokio::test]
async fn offline_cache_serves_stale_without_for_permission_or_wrong_password_and_expires_lru() {
    let clock = FakeClock::new(1_700_000_000);
    let cache_dir = TempDir::new("cache");
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("old.mkv", "old.mkv", 1, None)]);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, Some(&cache_dir), secrets);
    let source_id = add_webdav_source(&db, "");
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let fresh = cursor.next().await.unwrap().unwrap();
    assert!(fresh.complete && !fresh.stale);
    drop(cursor);
    // Wait for cache store task (done before final send).

    // Network fails with offline error -> cached snapshot is delivered stale.
    fs.set_list_error("", FakeError::Unreachable);
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let stale = cursor.next().await.unwrap().unwrap();
    assert!(stale.stale);
    assert_eq!(stale.read_at_epoch_sec, fresh.read_at_epoch_sec);
    assert_eq!(stale.entries[0].name, "old.mkv");

    // Permission denied never serves cached content.
    fs.set_list_error("", FakeError::PermissionDenied);
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    assert!(matches!(err, SourceError::PermissionDenied { .. }));

    // Network slower than 300ms: old content first marked stale, then new.
    fs.clear_list_error("");
    fs.set_dir("", vec![make_file("new.mkv", "new.mkv", 2, None)]);
    fs.set_list_delay("", Duration::from_secs(2));
    let list_before = fs.list_count();
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    for _ in 0..100 {
        if fs.list_count() > list_before {
            break;
        }
        tokio::task::yield_now().await;
    }
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    clock.advance(Duration::from_millis(400));
    let first = cursor.next().await.unwrap().unwrap();
    assert!(first.stale);
    assert_eq!(first.entries[0].name, "old.mkv");
    clock.advance(Duration::from_secs(2));
    let final_snapshot = loop {
        let item = cursor.next().await.unwrap().unwrap();
        if !item.stale && item.complete {
            break item;
        }
    };
    assert_eq!(final_snapshot.entries[0].name, "new.mkv");
    fs.set_list_delay("", Duration::ZERO);

    // Wait for the detached cache write triggered by the previous result.
    for _ in 0..100 {
        let digest = Sha256::digest(b"");
        let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let cache_file = cache_dir.path.join(source_id.to_string()).join(hash);
        if let Ok(bytes) = std::fs::read(&cache_file) {
            if String::from_utf8_lossy(&bytes).contains("new.mkv") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Cache directory corruption behaves as a miss.
    let digest = Sha256::digest(b"");
    let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let cache_file = cache_dir.path.join(source_id.to_string()).join(hash);
    std::fs::write(&cache_file, b"not-json").unwrap();
    fs.set_list_error("", FakeError::Unreachable);
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    assert_eq!(err, SourceError::Offline);
    assert!(!cache_file.exists());
    // Recreate a valid cache entry so the wrong-password check would have stale content to leak.
    fs.clear_list_error("");
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let _ = cursor.next().await.unwrap().unwrap();
    drop(cursor);

    // Wrong password never serves cached content (fresh manager has unknown auth state).
    fs.set_list_error("", FakeError::Unauthorized);
    let factory_wrong = TestFactory::new();
    factory_wrong.set_default(fs.clone());
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let manager_wrong = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default().with_cache_dir(&cache_dir.path),
        clock_arc,
        factory_wrong,
    );
    let mut cursor = manager_wrong
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    assert_eq!(err, SourceError::WrongPassword);
    // Cache directory pointing at a file: browsing still succeeds.
    let blocker = cache_dir.path.join("blocked");
    std::fs::write(&blocker, b"x").unwrap();
    common::add_source(
        &db,
        SourceKind::Webdav,
        "Second",
        "https://second.example/dav/",
        "",
        None,
        &[],
    );
    let factory = TestFactory::new();
    factory.set_default(fs.clone());
    let config = SourceManagerConfig::default().with_cache_dir(&blocker);
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let manager2 = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        config,
        clock_arc,
        factory,
    );
    let second_id = db
        .find_active_source_by_address(SourceKind::Webdav, "https://second.example/dav/")
        .unwrap()
        .unwrap()
        .id;
    fs.clear_list_error("");
    fs.set_list_delay("", Duration::ZERO);
    let mut cursor = manager2
        .open_folder(second_id, "", FolderQuery::default())
        .await
        .unwrap();
    let snap = cursor.next().await.unwrap().unwrap();
    assert_eq!(snap.entries[0].name, "new.mkv");
    let _ = manager;
}

#[tokio::test]
async fn cache_enforces_entry_limit_and_remove_source_deletes_cache() {
    let clock = FakeClock::new(1_700_000_000);
    let temp = TempDir::new("cache-limit");
    let cache = DirectoryCache::new(&temp.path);
    let entries: Vec<DirEntry> = Vec::new();
    for index in 0..2005 {
        cache
            .store_raw(1, &format!("folder-{index}"), &entries, false)
            .await
            .unwrap();
    }
    let count = cache.entry_count();
    assert!(count <= 2000, "cache kept {count} entries");
    cache.remove_source(1).await.unwrap();
    assert_eq!(cache.entry_count(), 0);
    let _ = clock;
}

#[tokio::test]
async fn summaries_are_ordered_limited_to_two_concurrent_flagged_and_cached() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "a");
    fs.add_file("a", "one.mkv", 1, None);
    fs.add_dir("a", "sub");
    fs.add_file("a", "photo.jpg", 1, None);
    fs.add_dir("", "b");
    fs.add_dir("b", "sub");
    fs.add_file("b", "x.srt", 1, None);
    fs.add_dir("", "locked");
    fs.set_list_error("locked", FakeError::PermissionDenied);
    fs.add_dir("", "big");
    for i in 0..2001 {
        fs.add_file("big", &format!("f{i}.txt"), 1, None);
    }
    fs.set_list_delay("a", Duration::from_secs(1));
    fs.set_list_delay("b", Duration::from_secs(1));
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, secrets);
    let source_id = add_webdav_source(&db, "");
    let mut summarizer = manager
        .summarize(
            source_id,
            vec!["a".into(), "b".into(), "locked".into(), "big".into()],
        )
        .await
        .unwrap();
    // Both workers start and hit their delays together, never more than two.
    for _ in 0..100 {
        if fs.list_count() >= 3 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(fs.max_active_lists() <= 2);
    clock.advance(Duration::from_secs(1));
    let first = summarizer.next().await.unwrap().unwrap();
    assert_eq!(first.path, "a");
    assert_eq!(first.folder_count, 1);
    assert_eq!(first.video_count, 1);
    assert_eq!(first.photo_count, 1);
    let second = summarizer.next().await.unwrap().unwrap();
    assert_eq!(second.path, "b");
    assert_eq!(second.folder_count, 1);
    assert_eq!(second.subtitle_count, 1);
    let third = summarizer.next().await.unwrap().unwrap();
    assert_eq!(third.path, "locked");
    assert!(third.locked);
    let fourth = summarizer.next().await.unwrap().unwrap();
    assert_eq!(fourth.path, "big");
    assert!(fourth.over_2000);
    assert!(summarizer.next().await.is_none());

    // Cached for ten minutes in memory.
    let before = fs.list_count();
    let mut summarizer = manager
        .summarize(source_id, vec!["big".into()])
        .await
        .unwrap();
    let cached = summarizer.next().await.unwrap().unwrap();
    assert_eq!(cached, fourth);
    assert_eq!(fs.list_count(), before);
    clock.advance(Duration::from_secs(601));
    let mut summarizer = manager
        .summarize(source_id, vec!["big".into()])
        .await
        .unwrap();
    let recomputed = summarizer.next().await.unwrap().unwrap();
    assert_eq!(recomputed.path, "big");
    assert!(fs.list_count() > before);
}

#[tokio::test]
async fn summarizer_drop_stops_workers() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "slow");
    fs.set_list_delay("slow", Duration::from_secs(30));
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, secrets);
    let source_id = add_webdav_source(&db, "");
    let summarizer = manager
        .summarize(source_id, vec!["slow".into()])
        .await
        .unwrap();
    for _ in 0..100 {
        if fs.list_count() > 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    let before = fs.list_dropped();
    drop(summarizer);
    for _ in 0..100 {
        if fs.list_dropped() > before {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(fs.list_dropped() > before);
}

#[tokio::test]
async fn suggest_folders_flattens_container_selects_categories_and_marks_locked() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "影音");
    fs.add_dir("", "照片");
    fs.add_dir("", "备份");
    fs.set_list_error("备份", FakeError::PermissionDenied);
    fs.add_dir("影音", "电影");
    fs.add_dir("影音", "剧集");
    fs.add_dir("影音", "动画");
    fs.add_dir("影音", "家庭录像");
    fs.add_dir("影音", "音乐");
    fs.add_file("影音/电影", "a.mkv", 1, None);
    fs.add_file("影音/剧集", "b.mkv", 1, None);
    fs.add_dir("影音/剧集", "Season 1");
    fs.add_file("影音/动画", "c.mkv", 1, None);
    fs.add_file("影音/家庭录像", "d.mp4", 1, None);
    fs.add_file("照片", "p.jpg", 1, None);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs, &clock, None, secrets);
    let source_id = add_webdav_source(&db, "");
    let suggestions = manager.suggest_folders(source_id).await.unwrap();
    assert!(suggestions.complete, "{suggestions:?}");
    assert!(
        !suggestions.items.iter().any(|item| item.path == "影音"),
        "container must be flattened"
    );
    let find = |path: &str| suggestions.items.iter().find(|i| i.path == path).unwrap();
    let movie = find("影音/电影");
    assert!(movie.selected);
    assert_eq!(movie.kind, Some(FolderKind::Movie));
    assert_eq!(movie.video_count, 1);
    let show = find("影音/剧集");
    assert!(show.selected);
    assert_eq!(show.kind, Some(FolderKind::Show));
    assert_eq!(show.subfolder_count, 1);
    let anime = find("影音/动画");
    assert!(anime.selected);
    assert_eq!(anime.kind, Some(FolderKind::Auto));
    assert!(!find("影音/家庭录像").selected);
    assert!(!find("影音/音乐").selected);
    assert!(!find("照片").selected);
    assert_eq!(find("照片").photo_count, 1);
    let backup = find("备份");
    assert!(backup.locked);
    assert!(!backup.selected);
}

#[tokio::test]
async fn suggest_folders_stops_at_call_budget_and_reports_incomplete() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    for i in 0..50 {
        fs.add_dir("", &format!("folder{i}"));
        fs.add_file(&format!("folder{i}"), "x.mkv", 1, None);
    }
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, None, secrets);
    let source_id = add_webdav_source(&db, "");
    let suggestions = manager.suggest_folders(source_id).await.unwrap();
    assert!(!suggestions.complete);
    assert!(fs.list_count() <= 40);
    assert!(!suggestions.items.is_empty());
}

#[tokio::test]
async fn folder_metadata_marks_rules_and_pins() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "电影");
    fs.add_dir("", "照片");
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs, &clock, None, secrets);
    let source_id = add_source(
        &db,
        SourceKind::Webdav,
        "Fake",
        "https://fake.example/dav/",
        "",
        None,
        &[
            LibraryFolderRule {
                path: String::new(),
                included: false,
                kind: FolderKind::Auto,
            },
            LibraryFolderRule {
                path: "电影".into(),
                included: true,
                kind: FolderKind::Movie,
            },
        ],
    )
    .id;
    db.pin_folder(source_id, "电影").unwrap();
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let snap = cursor.next().await.unwrap().unwrap();
    let movie = snap.entries.iter().find(|e| e.name == "电影").unwrap();
    assert_eq!(movie.in_library, Some(true));
    assert_eq!(movie.folder_kind, Some(FolderKind::Movie));
    assert!(movie.pinned);
    let photos = snap.entries.iter().find(|e| e.name == "照片").unwrap();
    assert_eq!(photos.in_library, Some(false));
    let _ = (EntryKind::File, DirEntry::clone);
}

#[tokio::test]
async fn cache_evicts_when_total_bytes_exceed_limit() {
    let temp = TempDir::new("cache-bytes");
    let cache = DirectoryCache::new(&temp.path);
    let big_name = "x".repeat(3 * 1024 * 1024);
    let entries = vec![make_file(&big_name, &big_name, 1, None)];
    for index in 0..12 {
        let _ = cache
            .store_raw(7, &format!("folder-{index}"), &entries, false)
            .await;
    }
    let mut total = 0u64;
    let mut stack = vec![temp.path.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    assert!(total <= 32 * 1024 * 1024, "cache bytes {total}");
    assert!(cache.entry_count() <= 11);
}

#[tokio::test]
async fn suggest_depth_limit_and_whole_server_three_levels() {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.add_dir("", "A");
    fs.add_dir("A", "B");
    fs.add_dir("A/B", "电影");
    fs.add_file("A/B/电影", "x.mkv", 1, None);
    let normal = suggest_folders_with_fs(fs.clone(), false, Arc::new(clock.clone())).await;
    assert!(normal.complete);
    assert!(!normal.items.iter().any(|i| i.path == "A/B/电影"));

    let clock2 = FakeClock::new(1_700_000_000);
    let fs2 = FakeFs::new(Some(Arc::new(clock2.clone())));
    fs2.add_dir("", "share");
    fs2.add_dir("share", "影音");
    fs2.add_dir("share/影音", "电影");
    fs2.add_file("share/影音/电影", "x.mkv", 1, None);
    let server = suggest_folders_with_fs(fs2, true, Arc::new(clock2)).await;
    assert!(server.complete);
    let movie = server
        .items
        .iter()
        .find(|item| item.path == "share/影音/电影")
        .expect("third level below share should be suggested");
    assert!(movie.selected);
    assert_eq!(movie.kind, Some(FolderKind::Movie));
}

#[tokio::test]
async fn offline_cached_snapshot_updates_source_status_offline() {
    let clock = FakeClock::new(1_700_000_000);
    let cache = TempDir::new("offline-status-cache");
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    let secrets = MemorySecretStore::new();
    let (manager, db, _) = manager_with_fs(fs.clone(), &clock, Some(&cache), secrets);
    let source_id = add_webdav_source(&db, "");
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let _ = cursor.next().await.unwrap().unwrap();
    drop(cursor);
    assert_eq!(
        manager
            .source_status(source_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SourceState::Online
    );
    fs.set_list_error("", FakeError::Unreachable);
    fs.set_check_error(Some(FakeError::Unreachable));
    let mut cursor = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .unwrap();
    let stale = cursor.next().await.unwrap().unwrap();
    assert!(stale.stale);
    assert_eq!(
        manager
            .source_status(source_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SourceState::Offline
    );
}
