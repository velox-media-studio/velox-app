use crate::support;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::{
    fdir, fdir_symlink, ffile, ffile_etag, never_cancel, wait_until, FakeError, FakeFolder, FakeFs,
};
use tokio_util::sync::CancellationToken;
use velox_model::library::{
    AttachmentKind, FileMatchState, FolderKind, LibraryFolderRule, LibraryQuery, MatchOrigin,
    MovieScrape, SourceInput, SourceKind,
};
use velox_scan::{
    scan_source, ScanCoordinator, ScanError, ScanFailureKind, ScanOptions, ScanOutcome,
    ScanProgress, ScanStage, UnsupportedKind,
};
use velox_storage::VeloxDatabase;

static SOURCE_COUNTER: AtomicU64 = AtomicU64::new(1);

fn memory_db() -> Arc<VeloxDatabase> {
    Arc::new(VeloxDatabase::open(":memory:").expect("open memory db"))
}

fn create_source(db: &VeloxDatabase, name: &str, kind: SourceKind) -> u64 {
    let id = SOURCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let address = match kind {
        SourceKind::Local => format!("/fictional/scan-{id}"),
        _ => format!("https://example.invalid/scan-{id}"),
    };
    db.create_source(&SourceInput {
        kind,
        name: name.to_string(),
        address,
        options: String::new(),
        credential_ref: None,
    })
    .expect("create source")
    .id
}

fn test_options() -> ScanOptions {
    ScanOptions {
        min_video_bytes: 1,
        retry_base_delay: Duration::ZERO,
        retry_max_delay: Duration::ZERO,
        ..Default::default()
    }
}

async fn run_scan(
    fs: &Arc<FakeFs>,
    db: &Arc<VeloxDatabase>,
    source_id: u64,
    scope: &str,
    options: ScanOptions,
) -> velox_scan::ScanReport {
    scan_source(
        fs.clone(),
        db.clone(),
        source_id,
        scope,
        options,
        never_cancel(),
        |_| {},
    )
    .await
    .expect("scan result")
}

fn folder_locators(db: &VeloxDatabase, source_id: u64, folder: &str) -> Vec<String> {
    db.list_folder(source_id, folder)
        .expect("list folder")
        .into_iter()
        .map(|file| file.locator)
        .collect()
}

fn file_id_for(db: &VeloxDatabase, source_id: u64, folder: &str, locator: &str) -> u64 {
    db.list_folder(source_id, folder)
        .expect("list folder")
        .into_iter()
        .find(|file| file.locator == locator)
        .unwrap_or_else(|| panic!("file {locator} not found in {folder}"))
        .file_id
}

fn movie_scrape(title: &str) -> MovieScrape {
    MovieScrape {
        title: title.to_string(),
        original_title: None,
        sort_title: None,
        year: Some(2020),
        overview: None,
        runtime_ms: None,
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(12345),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn revision(db: &VeloxDatabase) -> u64 {
    db.get_library_page(&LibraryQuery::default())
        .expect("page")
        .revision
}

#[tokio::test]
async fn scan_classifies_extensions_sizes_attachments_and_incomplete_files() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "media", SourceKind::Local);
    let ext = [
        "mkv", "mk3d", "mp4", "m4v", "mov", "avi", "wmv", "asf", "flv", "f4v", "webm", "ts",
        "m2ts", "mts", "mpg", "mpeg", "m2v", "vob", "ogv", "ogm", "rm", "rmvb", "3gp", "3g2",
        "divx", "dv", "mxf",
    ];
    let mut entries = vec![
        ffile("", "small.mkv", 99, 10),
        ffile("", "zero.mp4", 0, 10),
        ffile("", "empty.srt", 0, 10),
        ffile("", "notes.txt", 100, 10),
        ffile("", "movie.part", 100, 10),
        ffile("", "movie.mkv.crdownload", 100, 10),
        ffile("", "movie.mkv.!qb", 100, 10),
        ffile("", "movie.mkv.downloading", 100, 10),
        ffile("", "movie.mkv.tmp", 100, 10),
        ffile("", "sub.srt", 40, 10),
        ffile("", "ASS.SSA", 41, 10),
        ffile("", "info.nfo", 42, 10),
        ffile("", "poster.JPG", 43, 10),
        ffile("", "cover.webp", 44, 10),
        ffile("", "old.ttml", 45, 10),
    ];
    for ext_name in ext {
        let name = if ext_name == "mkv" {
            "video.MKV".to_string()
        } else {
            format!("video.{ext_name}")
        };
        entries.push(ffile("", &name, 100, 10));
    }
    entries.push(ffile("", "downloading.mkv", 100, 10));
    entries.push(ffile("", "downloading.mkv.aria2", 5, 10));
    entries.push(ffile("", "late.mkv", 100, 10));
    entries.push(ffile("", "late.mkv.ARIA2", 5, 10));
    fs.set_folder("", entries);
    let options = ScanOptions {
        batch_max_files: 1,
        min_video_bytes: 100,
        ..test_options()
    };
    let report = run_scan(&fs, &db, source, "", options).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    assert_eq!(report.files_new, ext.len() as u64);
    assert_eq!(report.files_scanned, ext.len() as u64);
    assert_eq!(report.files_changed, 0);
    assert_eq!(report.unreadable_folders.len(), 0);
    let locators = folder_locators(&db, source, "");
    assert_eq!(locators.len(), ext.len());
    assert!(!locators.iter().any(|name| name.starts_with("small.")));
    assert!(!locators.iter().any(|name| name.contains("downloading")));
    assert!(!locators.iter().any(|name| name.starts_with("late.")));
    let attachments = db.get_folder_attachments(source, "").expect("attachments");
    let kinds: HashMap<String, AttachmentKind> = attachments
        .into_iter()
        .map(|item| (item.name, item.kind))
        .collect();
    assert_eq!(kinds.get("sub.srt"), Some(&AttachmentKind::Subtitle));
    assert_eq!(kinds.get("ASS.SSA"), Some(&AttachmentKind::Subtitle));
    assert_eq!(kinds.get("info.nfo"), Some(&AttachmentKind::Nfo));
    assert_eq!(kinds.get("poster.JPG"), Some(&AttachmentKind::Image));
    assert_eq!(kinds.get("cover.webp"), Some(&AttachmentKind::Image));
    assert!(!kinds.contains_key("empty.srt"));
    assert!(!kinds.contains_key("old.ttml"));
    assert!(report.skipped >= 10);
}

#[tokio::test]
async fn scan_prunes_hidden_system_and_excluded_folders_but_follows_included_descendant() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "prune", SourceKind::Local);
    let hidden_names = [
        ".hidden",
        "@eaDir",
        "#recycle",
        "#snapshot",
        "@Recycle",
        "@Recently-Snapshot",
        ".@__thumb",
        "$RECYCLE.BIN",
        "System Volume Information",
        "lost+found",
        "__MACOSX",
        "Network Trash Folder",
        "Temporary Items",
    ];
    let mut root = vec![
        fdir("", "综艺"),
        fdir("", "完整排除"),
        fdir("", "可见"),
        ffile("", "root.mkv", 100, 1),
    ];
    for name in hidden_names {
        root.push(fdir("", name));
        fs.set_folder(name, vec![ffile(name, "secret.mkv", 100, 1)]);
    }
    let mut flagged = fdir("", "flagged");
    flagged.hidden = Some(true);
    root.push(flagged);
    fs.set_folder("flagged", vec![ffile("flagged", "secret.mkv", 100, 1)]);
    fs.set_folder("", root);
    fs.set_folder("可见", vec![ffile("可见", "ok.mkv", 100, 1)]);
    fs.set_folder(
        "综艺",
        vec![
            ffile("综艺", "excluded.mkv", 100, 1),
            fdir("综艺", "精选"),
            fdir("综艺", "无关"),
        ],
    );
    fs.set_folder("综艺/精选", vec![ffile("综艺/精选", "keep.mkv", 100, 1)]);
    fs.set_folder("综艺/无关", vec![ffile("综艺/无关", "skip.mkv", 100, 1)]);
    fs.set_folder("完整排除", vec![ffile("完整排除", "skip.mkv", 100, 1)]);
    db.set_library_folders(
        source,
        &[
            LibraryFolderRule {
                path: "综艺".to_string(),
                included: false,
                kind: FolderKind::Auto,
            },
            LibraryFolderRule {
                path: "综艺/精选".to_string(),
                included: true,
                kind: FolderKind::Auto,
            },
            LibraryFolderRule {
                path: "完整排除".to_string(),
                included: false,
                kind: FolderKind::Auto,
            },
        ],
    )
    .expect("rules");
    let report = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    let log = fs.list_log();
    for name in hidden_names {
        assert!(!log.iter().any(|path| path == name), "listed {name}");
    }
    assert!(!log.iter().any(|path| path == "flagged"));
    assert!(!log.iter().any(|path| path == "完整排除"));
    assert!(!log.iter().any(|path| path == "综艺/无关"));
    assert!(log.iter().any(|path| path == "综艺"));
    assert!(log.iter().any(|path| path == "综艺/精选"));
    assert_eq!(
        folder_locators(&db, source, "综艺/精选"),
        vec!["综艺/精选/keep.mkv"]
    );
    assert!(folder_locators(&db, source, "综艺").is_empty());
    assert!(folder_locators(&db, source, "完整排除").is_empty());
    assert_eq!(report.files_new, 3);
}

#[tokio::test]
async fn scan_bdmv_keeps_largest_stream_m2ts_and_reports_unsupported_discs() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "discs", SourceKind::Local);
    fs.set_folder(
        "",
        vec![
            fdir("", "BDMV"),
            fdir("", "VIDEO_TS"),
            ffile("", "movie.iso", 5_000, 1),
            ffile("", "keep.mkv", 100, 1),
        ],
    );
    fs.set_folder(
        "BDMV",
        vec![
            fdir("BDMV", "STREAM"),
            fdir("BDMV", "PLAYLIST"),
            ffile("BDMV", "root.m2ts", 9_000, 1),
        ],
    );
    fs.set_folder(
        "BDMV/STREAM",
        vec![
            ffile("BDMV/STREAM", "a.m2ts", 300, 1),
            ffile("BDMV/STREAM", "big.m2ts", 500, 1),
            ffile("BDMV/STREAM", "c.m2ts", 200, 1),
            ffile("BDMV/STREAM", "ignored.mkv", 900, 1),
            fdir("BDMV/STREAM", "sub"),
        ],
    );
    fs.set_folder(
        "BDMV/PLAYLIST",
        vec![ffile("BDMV/PLAYLIST", "p.m2ts", 900, 1)],
    );
    fs.set_folder("VIDEO_TS", vec![ffile("VIDEO_TS", "v.vob", 900, 1)]);
    let report = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    assert_eq!(
        folder_locators(&db, source, "BDMV/STREAM"),
        vec!["BDMV/STREAM/big.m2ts"]
    );
    assert!(folder_locators(&db, source, "BDMV/PLAYLIST").is_empty());
    assert!(folder_locators(&db, source, "VIDEO_TS").is_empty());
    let log = fs.list_log();
    assert!(!log.iter().any(|path| path == "BDMV/PLAYLIST"));
    assert!(!log.iter().any(|path| path == "VIDEO_TS"));
    assert!(report
        .unsupported
        .iter()
        .any(|item| { item.path == "VIDEO_TS" && item.kind == UnsupportedKind::VideoTs }));
    assert!(report
        .unsupported
        .iter()
        .any(|item| item.path == "movie.iso" && item.kind == UnsupportedKind::Iso));
    assert_eq!(report.files_new, 2);
}

#[tokio::test]
async fn scan_streams_batches_and_flushes_after_delay_before_folder_finishes() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "stream", SourceKind::Local);
    fs.set_folder_config(
        "",
        FakeFolder {
            entries: vec![
                ffile("", "one.mkv", 100, 1),
                ffile("", "two.mkv", 100, 2),
                ffile("", "three.mkv", 100, 3),
            ],
            batch_size: 1,
            batch_delay: Duration::from_millis(200),
            list_delay: Duration::ZERO,
            errors: Default::default(),
            fail_after: Default::default(),
        },
    );
    let options = ScanOptions {
        batch_max_files: 500,
        batch_max_delay: Duration::from_millis(20),
        ..test_options()
    };
    let fs_scan = fs.clone();
    let db_scan = db.clone();
    let task = tokio::spawn(async move {
        scan_source(
            fs_scan,
            db_scan,
            source,
            "",
            options,
            never_cancel(),
            |_| {},
        )
        .await
        .expect("scan")
    });
    assert!(
        wait_until(Duration::from_millis(120), || {
            folder_locators(&db, source, "").len() == 1
        })
        .await,
        "first batch should be written before the folder listing finishes"
    );
    assert!(!task.is_finished());
    let report = task.await.expect("join");
    assert_eq!(report.files_new, 3);
    assert_eq!(folder_locators(&db, source, "").len(), 3);
    let log = fs.list_log();
    assert_eq!(log.iter().filter(|path| path.is_empty()).count(), 1);
}

#[tokio::test]
async fn scan_retries_transient_errors_and_protects_unreadable_and_partial_folders() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "retry", SourceKind::Local);
    fs.set_folder(
        "",
        vec![
            fdir("", "ok"),
            fdir("", "flaky"),
            fdir("", "denied"),
            fdir("", "mid"),
            fdir("", "gone"),
        ],
    );
    fs.set_folder("ok", vec![ffile("ok", "a.mkv", 100, 10)]);
    fs.set_folder("flaky", vec![ffile("flaky", "b.mkv", 100, 10)]);
    fs.set_folder("denied", vec![ffile("denied", "c.mkv", 100, 10)]);
    fs.set_folder("mid", vec![ffile("mid", "old.mkv", 100, 10)]);
    fs.set_folder("gone", vec![ffile("gone", "g.mkv", 100, 10)]);
    let first = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(first.files_new, 5);
    let ids: HashMap<String, u64> = ["ok", "flaky", "denied", "mid", "gone"]
        .iter()
        .map(|folder| {
            let fid = file_id_for(
                &db,
                source,
                folder,
                &format!(
                    "{folder}/{}.mkv",
                    match *folder {
                        "ok" => "a",
                        "flaky" => "b",
                        "denied" => "c",
                        "mid" => "old",
                        _ => "g",
                    }
                ),
            );
            (folder.to_string(), fid)
        })
        .collect();

    // Second scan: ok unchanged, flaky succeeds on third attempt, denied fails,
    // mid disconnects mid-listing every time, gone returns NotFound.
    fs.push_error("flaky", Some(FakeError::Timeout));
    fs.push_error("flaky", Some(FakeError::ConnectionReset));
    fs.push_error("flaky", None);
    fs.push_error("denied", Some(FakeError::PermissionDenied));
    let mut mid = FakeFolder::new(vec![
        ffile("mid", "new.mkv", 100, 11),
        ffile("mid", "old.mkv", 100, 10),
    ]);
    mid.batch_size = 1;
    mid.fail_after.push_back(Some((1, FakeError::Interrupted)));
    mid.fail_after.push_back(Some((1, FakeError::Interrupted)));
    mid.fail_after.push_back(Some((1, FakeError::Interrupted)));
    fs.set_folder_config("mid", mid);
    fs.push_error("gone", Some(FakeError::NotFound));
    fs.clear_logs();
    let report = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    let flaky_lists = fs.list_log().iter().filter(|path| *path == "flaky").count();
    assert_eq!(flaky_lists, 3, "flaky should be tried three times");
    assert!(report
        .unreadable_folders
        .iter()
        .any(|item| item.path == "denied"));
    assert!(report
        .unreadable_folders
        .iter()
        .any(|item| item.path == "mid"));
    assert!(report
        .unreadable_folders
        .iter()
        .all(|item| !item.reason.contains("http") && !item.reason.contains("keychain")));
    assert_eq!(report.files_unchanged, 2); // ok + flaky
    assert_eq!(report.files_marked_missing, 1); // gone
    assert!(db.get_file_detail(ids["denied"]).expect("detail").is_some());
    let denied = db.get_file_detail(ids["denied"]).unwrap().unwrap();
    assert!(denied.file.missing_since_epoch_sec.is_none());
    let mid_old = db.get_file_detail(ids["mid"]).unwrap().unwrap();
    assert!(mid_old.file.missing_since_epoch_sec.is_none());
    let gone = db.get_file_detail(ids["gone"]).unwrap().unwrap();
    assert!(gone.file.missing_since_epoch_sec.is_some());
    assert!(folder_locators(&db, source, "mid").contains(&"mid/new.mkv".to_string()));
}

#[tokio::test]
async fn scan_aborts_offline_after_three_network_failures_and_on_unreachable_root() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "offline", SourceKind::Local);
    fs.set_folder(
        "",
        vec![fdir("", "a"), fdir("", "b"), fdir("", "c"), fdir("", "d")],
    );
    for name in ["a", "b", "c", "d"] {
        fs.set_folder(name, vec![ffile(name, "v.mkv", 100, 1)]);
    }
    let first = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(first.files_new, 4);
    for name in ["a", "b", "c"] {
        for _ in 0..3 {
            fs.push_error(name, Some(FakeError::Timeout));
        }
    }
    let report = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Offline);
    assert_eq!(
        report.failure.as_ref().map(|f| f.kind),
        Some(ScanFailureKind::Network)
    );
    assert_eq!(report.files_marked_missing, 0);
    assert!(!db.get_source(source).unwrap().unwrap().available);
    for folder in ["a", "b", "c", "d"] {
        let file = db.list_folder(source, folder).unwrap();
        assert_eq!(file.len(), 1, "existing file protected in {folder}");
    }

    // Root connection failure is offline and preserves all files.
    let empty_fs = Arc::new(FakeFs::new());
    let report = run_scan(&empty_fs, &db, source, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Offline);
    assert_eq!(report.files_marked_missing, 0);
    assert_eq!(db.list_folder(source, "a").unwrap().len(), 1);

    // Root authentication failure uses fail_scan and is distinct from offline.
    let auth_fs = Arc::new(FakeFs::new());
    auth_fs.push_error("", None);
    auth_fs.set_folder_config(
        "",
        FakeFolder {
            entries: Vec::new(),
            batch_size: 64,
            batch_delay: Duration::ZERO,
            list_delay: Duration::ZERO,
            errors: Default::default(),
            fail_after: Default::default(),
        },
    );
    auth_fs.update_folder("", |folder| {
        folder.errors.push_back(Some(FakeError::Unauthorized))
    });
    let report = run_scan(&auth_fs, &db, source, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Failed);
    assert_eq!(
        report.failure.as_ref().map(|f| f.kind),
        Some(ScanFailureKind::Unauthorized)
    );
    let message = report.failure.unwrap().message;
    assert!(!message.contains("http") && !message.contains("token") && !message.contains('@'));
    let stored = db.get_source(source).unwrap().unwrap();
    assert_eq!(
        stored.last_scan_status,
        Some(velox_model::library::ScanStatus::Failed)
    );
    assert!(stored.last_scan_message.is_some());
    assert_eq!(db.list_folder(source, "a").unwrap().len(), 1);
}

#[tokio::test]
async fn scan_cancel_stops_requests_keeps_written_and_preserves_availability() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "cancel", SourceKind::Local);
    fs.set_folder("", vec![ffile("", "a.mkv", 100, 1), fdir("", "slow")]);
    let mut slow = FakeFolder::new(vec![ffile("slow", "s.mkv", 100, 1)]);
    slow.list_delay = Duration::from_secs(60);
    fs.set_folder_config("slow", slow);
    let cancel = CancellationToken::new();
    let fs_scan = fs.clone();
    let db_scan = db.clone();
    let cancel_clone = cancel.clone();
    let task = tokio::spawn(async move {
        scan_source(
            fs_scan,
            db_scan,
            source,
            "",
            ScanOptions {
                batch_max_files: 1,
                ..test_options()
            },
            cancel_clone,
            |_| {},
        )
        .await
        .expect("scan")
    });
    assert!(
        wait_until(Duration::from_secs(2), || {
            !folder_locators(&db, source, "").is_empty()
        })
        .await
    );
    assert!(
        wait_until(Duration::from_secs(2), || {
            fs.list_log().iter().any(|path| path == "slow")
        })
        .await
    );
    let started = Instant::now();
    cancel.cancel();
    let report = task.await.unwrap();
    let cancelled_after = started.elapsed();
    assert!(
        cancelled_after < Duration::from_secs(20),
        "took {cancelled_after:?}"
    );
    assert_eq!(report.outcome, ScanOutcome::Cancelled);
    assert_eq!(folder_locators(&db, source, ""), vec!["a.mkv"]);
    let source_after = db.get_source(source).unwrap().unwrap();
    assert!(source_after.available);
    let log_after = fs.list_log();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(log_after, fs.list_log());
    assert_eq!(db.list_folder(source, "slow").unwrap().len(), 0);
}

#[tokio::test]
async fn scan_cancel_during_database_write_completes_cleanly() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "cancel-write", SourceKind::Local);
    let entries: Vec<_> = (0..1500)
        .map(|index| ffile("", &format!("v{index:04}.mkv"), 100, index as i64))
        .collect();
    fs.set_folder("", entries);
    let cancel = CancellationToken::new();
    let cancel_cb = cancel.clone();
    let seen = Arc::new(Mutex::new(false));
    let seen_cb = seen.clone();
    let report = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        ScanOptions {
            batch_max_files: 100,
            ..test_options()
        },
        cancel,
        move |progress: ScanProgress| {
            if progress.files_new > 0 && !*seen_cb.lock().unwrap() {
                *seen_cb.lock().unwrap() = true;
                cancel_cb.cancel();
            }
        },
    )
    .await
    .expect("scan");
    assert!(matches!(
        report.outcome,
        ScanOutcome::Cancelled | ScanOutcome::Completed
    ));
    let written = folder_locators(&db, source, "").len();
    assert!(written > 0);
    assert!(db.get_source(source).unwrap().unwrap().available);
}

#[tokio::test]
async fn scan_deleted_scope_deleted_subfolder_and_empty_root_protection() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "deleted", SourceKind::Local);
    fs.set_folder("", vec![fdir("", "电影"), ffile("", "keep.mkv", 100, 1)]);
    fs.set_folder("电影", vec![ffile("电影", "a.mkv", 100, 1)]);
    let first = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(first.files_new, 2);
    let movie_id = file_id_for(&db, source, "电影", "电影/a.mkv");

    // Empty root listing keeps files due to the empty-scan guard.
    fs.set_folder("", Vec::new());
    let empty = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(empty.outcome, ScanOutcome::Completed);
    assert!(empty.empty_scan_skipped);
    assert_eq!(empty.files_marked_missing, 0);
    assert!(db
        .get_file_detail(movie_id)
        .unwrap()
        .unwrap()
        .file
        .missing_since_epoch_sec
        .is_none());

    // Root lists the folder but the folder itself is gone: treat as empty.
    fs.set_folder("", vec![fdir("", "电影"), ffile("", "keep.mkv", 100, 1)]);
    fs.remove_folder("电影");
    let sub_deleted = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(sub_deleted.files_marked_missing, 1);
    assert!(db
        .get_file_detail(movie_id)
        .unwrap()
        .unwrap()
        .file
        .missing_since_epoch_sec
        .is_some());

    // Scoped scan on a deleted folder confirms root readability and marks only it.
    let scoped_source = create_source(&db, "deleted-scope", SourceKind::Local);
    fs.set_folder("", vec![fdir("", "电影"), ffile("", "keep.mkv", 100, 1)]);
    fs.set_folder("电影", vec![ffile("电影", "a.mkv", 100, 1)]);
    let scoped_first = run_scan(&fs, &db, scoped_source, "", test_options()).await;
    assert_eq!(scoped_first.files_new, 2);
    let scoped_movie = file_id_for(&db, scoped_source, "电影", "电影/a.mkv");
    fs.set_folder("", vec![ffile("", "keep.mkv", 100, 1)]);
    fs.remove_folder("电影");
    let scoped = run_scan(&fs, &db, scoped_source, "电影", test_options()).await;
    assert_eq!(scoped.outcome, ScanOutcome::Completed);
    assert_eq!(scoped.files_marked_missing, 1);
    assert!(db
        .get_file_detail(scoped_movie)
        .unwrap()
        .unwrap()
        .file
        .missing_since_epoch_sec
        .is_some());

    // If root is also unreadable, a deleted scope is offline instead.
    let offline_source = create_source(&db, "deleted-offline", SourceKind::Local);
    let offline_fs = Arc::new(FakeFs::new());
    offline_fs.set_folder("", vec![fdir("", "电影")]);
    offline_fs.set_folder("电影", vec![ffile("电影", "a.mkv", 100, 1)]);
    let _ = run_scan(&offline_fs, &db, offline_source, "", test_options()).await;
    let missing_fs = Arc::new(FakeFs::new());
    missing_fs.push_error("电影", Some(FakeError::NotFound));
    let offline = run_scan(&missing_fs, &db, offline_source, "电影", test_options()).await;
    assert_eq!(offline.outcome, ScanOutcome::Offline);
}

#[tokio::test]
async fn scan_move_recognition_preserves_ids_links_progress_and_manual_state() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "moves", SourceKind::Local);
    let size = 2 * 1024 * 1024;
    fs.set_folder("", vec![ffile("", "old.mkv", size, 1000)]);
    let opts = ScanOptions {
        min_video_bytes: 1024 * 1024,
        ..test_options()
    };
    let first = run_scan(&fs, &db, source, "", opts.clone()).await;
    assert_eq!(first.files_new, 1);
    let old_id = file_id_for(&db, source, "", "old.mkv");
    let outcome = db
        .write_movie_match(&[old_id], &movie_scrape("Move Test"), MatchOrigin::Auto)
        .expect("match");
    let movie_id = outcome.item.expect("movie").id;
    db.save_play_state(old_id, 120_000, 600_000, false, 50)
        .expect("progress");
    fs.set_folder("", vec![ffile("", "renamed.mkv", size, 1001)]);
    let moved = run_scan(&fs, &db, source, "", opts.clone()).await;
    assert_eq!(moved.outcome, ScanOutcome::Completed);
    assert_eq!(moved.files_moved, 1);
    assert_eq!(moved.files_new, 0);
    assert_eq!(moved.files_marked_missing, 0);
    assert_eq!(file_id_for(&db, source, "", "renamed.mkv"), old_id);
    let detail = db.get_file_detail(old_id).unwrap().unwrap();
    assert_eq!(detail.file.folder, "");
    assert_eq!(detail.file.match_state, FileMatchState::Pending);
    assert_eq!(detail.file.metadata.modified_at_epoch_sec, Some(1001));
    assert_eq!(
        db.get_play_state(old_id).unwrap().unwrap().position_ms,
        120_000
    );
    let movie = db.get_movie_detail(movie_id).unwrap().unwrap();
    assert_eq!(movie.versions.len(), 1);
    assert_eq!(movie.versions[0].file.id, old_id);

    // Manual match stays manual across another move.
    db.link_files(
        &[old_id],
        &velox_model::library::FileTarget::Movie(movie_id),
        MatchOrigin::Manual,
    )
    .expect("manual");
    fs.set_folder("", vec![ffile("", "moved-again.mkv", size, 1001)]);
    let moved_again = run_scan(&fs, &db, source, "", opts).await;
    assert_eq!(moved_again.files_moved, 1);
    assert_eq!(
        db.get_file_detail(old_id)
            .unwrap()
            .unwrap()
            .file
            .match_state,
        FileMatchState::Manual
    );
}

#[tokio::test]
async fn scan_move_requires_stat_when_old_folder_is_unreadable_or_outside_scope() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let size = 2 * 1024 * 1024;
    let opts = ScanOptions {
        min_video_bytes: 1024 * 1024,
        ..test_options()
    };

    // Scoped scan cannot see an existing old path outside the scope: stat must
    // reject the move when the old path still exists.
    let source = create_source(&db, "move-stat-scope", SourceKind::Local);
    fs.set_folder("", vec![fdir("", "old"), fdir("", "new")]);
    fs.set_folder("old", vec![ffile("old", "movie.mkv", size, 100)]);
    fs.set_folder("new", Vec::new());
    let first = run_scan(&fs, &db, source, "", opts.clone()).await;
    assert_eq!(first.files_new, 1);
    let old_id = file_id_for(&db, source, "old", "old/movie.mkv");
    fs.set_folder("new", vec![ffile("new", "movie.mkv", size, 101)]);
    let rejected = run_scan(&fs, &db, source, "new", opts.clone()).await;
    assert_eq!(rejected.files_moved, 0);
    assert_eq!(rejected.files_new, 1);
    assert_eq!(file_id_for(&db, source, "old", "old/movie.mkv"), old_id);
    assert_eq!(
        fs.stat_log()
            .iter()
            .filter(|p| *p == "old/movie.mkv")
            .count(),
        1
    );

    // With the old path actually gone, stat NotFound confirms the move.
    let source2 = create_source(&db, "move-stat-accept", SourceKind::Local);
    fs.remove_folder("old");
    fs.remove_folder("new");
    fs.set_folder("", vec![fdir("", "old"), fdir("", "new")]);
    fs.set_folder("old", vec![ffile("old", "movie.mkv", size, 100)]);
    fs.set_folder("new", Vec::new());
    let _ = run_scan(&fs, &db, source2, "", opts.clone()).await;
    let old2_id = file_id_for(&db, source2, "old", "old/movie.mkv");
    fs.remove_folder("old");
    fs.set_folder("", vec![fdir("", "new")]);
    fs.set_folder("new", vec![ffile("new", "renamed.mkv", size, 100)]);
    let accepted = run_scan(&fs, &db, source2, "new", opts.clone()).await;
    assert_eq!(accepted.files_moved, 1);
    assert_eq!(file_id_for(&db, source2, "new", "new/renamed.mkv"), old2_id);

    // Unreadable old folder: stat error other than NotFound rejects the move.
    let source3 = create_source(&db, "move-stat-unreadable", SourceKind::Local);
    fs.remove_folder("new");
    fs.set_folder("", vec![fdir("", "bad"), fdir("", "new")]);
    fs.set_folder("bad", vec![ffile("bad", "movie.mkv", size, 500)]);
    fs.set_folder("new", Vec::new());
    let _ = run_scan(&fs, &db, source3, "", opts.clone()).await;
    let bad_id = file_id_for(&db, source3, "bad", "bad/movie.mkv");
    fs.set_folder("new", vec![ffile("new", "other.mkv", size, 500)]);
    fs.push_error("bad", Some(FakeError::PermissionDenied));
    fs.push_stat_error("bad/movie.mkv", Some(FakeError::PermissionDenied));
    let bad_rejected = run_scan(&fs, &db, source3, "", opts).await;
    assert_eq!(bad_rejected.files_moved, 0);
    let new_other_id = file_id_for(&db, source3, "new", "new/other.mkv");
    assert_ne!(new_other_id, bad_id);
    assert!(db
        .get_file_detail(bad_id)
        .unwrap()
        .unwrap()
        .file
        .missing_since_epoch_sec
        .is_none());
    assert!(fs.stat_log().iter().any(|p| p == "bad/movie.mkv"));
}

#[tokio::test]
async fn scan_preserves_unicode_special_names_case_and_unicode_normalization() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "names", SourceKind::Local);
    let names = [
        "中文 电影.mkv",
        "日本語 アニメ.mkv",
        "🎬 emoji 😀.mkv",
        "space  name.mp4",
        "hash#percent%question?.mkv",
        "Case.mkv",
        "case.mkv",
        "caf\u{e9}.mkv",
        "cafe\u{301}.mkv",
    ];
    let entries: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(index, name)| ffile("", name, 100, index as i64))
        .collect();
    fs.set_folder("", entries);
    let report = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(report.files_new, names.len() as u64);
    let mut stored = folder_locators(&db, source, "");
    stored.sort();
    let mut expected: Vec<String> = names.iter().map(|name| name.to_string()).collect();
    expected.sort();
    assert_eq!(stored, expected);
}

#[tokio::test]
async fn scan_folder_rules_recompute_membership_and_attach_nfo_pending_reset() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "attachments", SourceKind::Local);
    db.set_library_folders(
        source,
        &[LibraryFolderRule {
            path: "show".to_string(),
            included: true,
            kind: FolderKind::Auto,
        }],
    )
    .unwrap();
    fs.set_folder("", vec![fdir("", "show")]);
    fs.set_folder(
        "show",
        vec![
            ffile("show", "ep.mkv", 100, 1),
            fdir("show", "sub"),
            ffile("show", "ep.srt", 10, 1),
        ],
    );
    fs.set_folder("show/sub", vec![ffile("show/sub", "ep2.mkv", 100, 1)]);
    let first = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(first.files_new, 2);
    let id1 = file_id_for(&db, source, "show", "show/ep.mkv");
    let id2 = file_id_for(&db, source, "show/sub", "show/sub/ep2.mkv");
    db.mark_match_attempted(&[id1, id2]).unwrap();
    assert_eq!(
        db.get_file_detail(id1).unwrap().unwrap().file.match_state,
        FileMatchState::Auto
    );
    // NFO change resets only direct folder automatic matches.
    fs.set_folder(
        "show",
        vec![
            ffile("show", "ep.mkv", 100, 1),
            fdir("show", "sub"),
            ffile("show", "ep.srt", 10, 1),
            ffile("show", "episode.nfo", 20, 1),
        ],
    );
    let _ = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(
        db.get_file_detail(id1).unwrap().unwrap().file.match_state,
        FileMatchState::Pending
    );
    assert_eq!(
        db.get_file_detail(id2).unwrap().unwrap().file.match_state,
        FileMatchState::Auto
    );
    db.mark_match_attempted(&[id1, id2]).unwrap();
    fs.set_folder(
        "show",
        vec![
            ffile("show", "ep.mkv", 100, 1),
            fdir("show", "sub"),
            ffile("show", "ep.srt", 10, 1),
            ffile("show", "episode.nfo", 20, 1),
            ffile("show", "tvshow.nfo", 30, 1),
        ],
    );
    let _ = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(
        db.get_file_detail(id1).unwrap().unwrap().file.match_state,
        FileMatchState::Pending
    );
    assert_eq!(
        db.get_file_detail(id2).unwrap().unwrap().file.match_state,
        FileMatchState::Pending
    );
    let attachments = db.get_folder_attachments(source, "show").unwrap();
    assert!(attachments.iter().any(|a| a.name == "tvshow.nfo"));
    assert!(attachments.iter().any(|a| a.name == "ep.srt"));
    // Folder removed while the root still has other content clears attachments.
    fs.set_folder("", vec![ffile("", "other.mkv", 100, 1)]);
    let _ = run_scan(&fs, &db, source, "", test_options()).await;
    assert!(db
        .get_folder_attachments(source, "show")
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn scan_progress_is_rate_limited_and_final_is_delivered() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "progress", SourceKind::Local);
    let folders: Vec<_> = (0..8).map(|i| format!("d{i}")).collect();
    fs.set_folder("", folders.iter().map(|name| fdir("", name)).collect());
    for (index, name) in folders.iter().enumerate() {
        let mut folder = FakeFolder::new(vec![
            ffile(name, "a.mkv", 100, 1),
            ffile(name, "b.mkv", 100, 2),
        ]);
        folder.batch_size = 1;
        folder.batch_delay = Duration::from_millis(30);
        folder.list_delay = Duration::from_millis(20) * index as u32;
        fs.set_folder_config(name, folder);
    }
    let events: Arc<Mutex<Vec<(Instant, ScanProgress)>>> = Arc::new(Mutex::new(Vec::new()));
    let events_cb = events.clone();
    let report = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        ScanOptions {
            batch_max_files: 1,
            max_concurrent_folders: 2,
            ..test_options()
        },
        never_cancel(),
        move |progress| {
            events_cb.lock().unwrap().push((Instant::now(), progress));
        },
    )
    .await
    .expect("scan");
    assert_eq!(report.files_new, 16);
    let captured = events.lock().unwrap().clone();
    assert!(!captured.is_empty());
    assert_eq!(captured.last().unwrap().1.stage, ScanStage::Completed);
    let final_index = captured.len() - 1;
    for window in captured[..final_index].windows(2) {
        let gap = window[1].0.saturating_duration_since(window[0].0);
        assert!(
            gap >= Duration::from_millis(170),
            "progress too fast: {gap:?}"
        );
    }
    assert!(captured[..final_index].len() <= 10);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_slow_and_panicking_progress_callbacks_do_not_block_or_break_scan() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "slow-progress", SourceKind::Local);
    fs.set_folder(
        "",
        vec![ffile("", "a.mkv", 100, 1), ffile("", "b.mkv", 100, 2)],
    );
    let slow_events: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let slow_cb = slow_events.clone();
    // The callback stays stuck until the scan has returned.
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    // A task of its own, so the timeout can still fire if the callback blocks
    // the thread that polls the scan.
    let mut scan = tokio::spawn(scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        test_options(),
        never_cancel(),
        move |progress| {
            let _ = release_rx.lock().unwrap().recv();
            slow_cb.lock().unwrap().push(progress);
        },
    ));
    let finished = tokio::time::timeout(Duration::from_secs(20), &mut scan).await;
    drop(release_tx);
    let report = finished
        .expect("slow callback blocked scan")
        .expect("join")
        .expect("slow scan");
    assert_eq!(report.files_new, 2);
    assert!(
        wait_until(Duration::from_secs(2), || {
            slow_events
                .lock()
                .unwrap()
                .last()
                .is_some_and(|p| p.stage == ScanStage::Completed)
        })
        .await
    );

    let panics = Arc::new(AtomicU64::new(0));
    let panics_cb = panics.clone();
    let source2 = create_source(&db, "panic-progress", SourceKind::Local);
    let report = scan_source(
        fs,
        db,
        source2,
        "",
        test_options(),
        never_cancel(),
        move |_| {
            panics_cb.fetch_add(1, Ordering::SeqCst);
            panic!("callback panic is isolated");
        },
    )
    .await
    .expect("panic scan");
    assert_eq!(report.files_new, 2);
}

#[tokio::test]
async fn scan_rejects_metadata_server_source_kinds() {
    let db = memory_db();
    let fs = Arc::new(FakeFs::new());
    for kind in [SourceKind::Jellyfin, SourceKind::Emby, SourceKind::Plex] {
        let source = create_source(&db, "server", kind);
        let method = scan_source(
            fs.clone(),
            db.clone(),
            source,
            "",
            test_options(),
            never_cancel(),
            |_| {},
        );
        let error = match method.await {
            Ok(_) => panic!("server sources must not be scanned as files"),
            Err(error) => error,
        };
        assert!(matches!(error, ScanError::UnsupportedSourceKind { .. }));
        assert_eq!(
            db.get_source(source).unwrap().unwrap().last_scan_status,
            None
        );
    }
}

#[tokio::test]
async fn scan_source_removed_during_scan_stops_quietly() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "removed", SourceKind::Local);
    let mut folder = FakeFolder::new(vec![ffile("", "a.mkv", 100, 1)]);
    folder.list_delay = Duration::from_millis(120);
    fs.set_folder_config("", folder);
    let fs_scan = fs.clone();
    let db_scan = db.clone();
    let task = tokio::spawn(async move {
        scan_source(
            fs_scan,
            db_scan,
            source,
            "",
            test_options(),
            never_cancel(),
            |_| {},
        )
        .await
    });
    assert!(
        wait_until(Duration::from_secs(1), || {
            fs.list_log().iter().any(|path| path.is_empty())
        })
        .await
    );
    db.remove_source(source).expect("remove source");
    let result = task.await.unwrap();
    let report = result.expect("removal is not an error");
    assert_eq!(report.outcome, ScanOutcome::Cancelled);
    assert!(db.get_source(source).unwrap().is_none());
}

#[tokio::test]
async fn coordinator_coalesces_same_scope_and_serializes_different_scopes() {
    let db = memory_db();
    let coordinator = Arc::new(ScanCoordinator::new(db.clone()));
    let source = create_source(&db, "coord", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    let mut root = FakeFolder::new(vec![
        ffile("", "a.mkv", 100, 1),
        fdir("", "s1"),
        fdir("", "s2"),
    ]);
    root.list_delay = Duration::from_millis(120);
    fs.set_folder_config("", root);
    fs.set_folder_config(
        "s1",
        FakeFolder {
            entries: vec![ffile("s1", "one.mkv", 100, 1)],
            list_delay: Duration::from_millis(100),
            ..FakeFolder::new(Vec::new())
        },
    );
    fs.set_folder_config(
        "s2",
        FakeFolder {
            entries: vec![ffile("s2", "two.mkv", 100, 1)],
            list_delay: Duration::from_millis(100),
            ..FakeFolder::new(Vec::new())
        },
    );
    let events_a: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let events_b = events_a.clone();
    let c1 = coordinator.clone();
    let fs1 = fs.clone();
    let events_a_cb = events_a.clone();
    let fut1 = async move {
        c1.request(fs1, source, "", test_options(), never_cancel(), move |p| {
            events_a_cb.lock().unwrap().push(p)
        })
        .await
        .unwrap()
    };
    let c2 = coordinator.clone();
    let fs2 = fs.clone();
    let events_b_cb = events_b.clone();
    let fut2 = async move {
        c2.request(fs2, source, "", test_options(), never_cancel(), move |p| {
            events_b_cb.lock().unwrap().push(p)
        })
        .await
        .unwrap()
    };
    let (r1, r2) = tokio::join!(fut1, fut2);
    assert!(Arc::ptr_eq(&r1, &r2));
    assert_eq!(r1.files_new, 3);
    assert_eq!(
        fs.list_log().iter().filter(|path| path.is_empty()).count(),
        1,
        "same scope scan must run once"
    );
    assert_eq!(
        events_a.lock().unwrap().last().unwrap().stage,
        ScanStage::Completed
    );
    let len_a = events_a.lock().unwrap().len();
    let len_b = events_b.lock().unwrap().len();
    assert_eq!(len_a, len_b);

    // Different scopes on the same source run sequentially.
    fs.clear_logs();
    let c1 = coordinator.clone();
    let fs1 = fs.clone();
    let f1 = async move {
        c1.request(fs1, source, "s1", test_options(), never_cancel(), |_| {})
            .await
            .unwrap()
    };
    let c2 = coordinator.clone();
    let fs2 = fs.clone();
    let f2 = async move {
        c2.request(fs2, source, "s2", test_options(), never_cancel(), |_| {})
            .await
            .unwrap()
    };
    let started = Instant::now();
    let (r1, r2) = tokio::join!(f1, f2);
    assert_eq!(r1.files_scanned + r2.files_scanned, 2);
    assert!(started.elapsed() >= Duration::from_millis(180));
    let log = fs.list_log();
    assert_eq!(log.iter().filter(|p| *p == "s1").count(), 1);
    assert_eq!(log.iter().filter(|p| *p == "s2").count(), 1);
}

#[tokio::test]
async fn coordinator_joins_pending_whole_source_and_limits_two_sources() {
    let id = std::process::id();
    let db_path = std::env::temp_dir().join(format!("velox_scan_coord_{id}.sqlite"));
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
    let db = Arc::new(VeloxDatabase::open(&db_path).expect("open coordinator db"));
    let coordinator = Arc::new(ScanCoordinator::new(db.clone()));
    let source = create_source(&db, "coord-full", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    let mut root = FakeFolder::new(vec![
        fdir("", "blocking"),
        fdir("", "sub"),
        ffile("", "root.mkv", 100, 1),
    ]);
    root.list_delay = Duration::from_millis(50);
    fs.set_folder_config("", root);
    fs.set_folder_config(
        "blocking",
        FakeFolder {
            entries: vec![ffile("blocking", "b.mkv", 100, 1)],
            list_delay: Duration::from_millis(200),
            ..FakeFolder::new(Vec::new())
        },
    );
    fs.set_folder_config("sub", FakeFolder::new(vec![ffile("sub", "s.mkv", 100, 1)]));
    let c0 = coordinator.clone();
    let fs0 = fs.clone();
    let first = tokio::spawn(async move {
        c0.request(
            fs0,
            source,
            "blocking",
            test_options(),
            never_cancel(),
            |_| {},
        )
        .await
        .unwrap()
    });
    assert!(
        wait_until(Duration::from_secs(1), || {
            fs.list_log().iter().any(|p| p == "blocking")
        })
        .await
    );
    let c1 = coordinator.clone();
    let fs1 = fs.clone();
    let full = tokio::spawn(async move {
        c1.request(fs1, source, "", test_options(), never_cancel(), |_| {})
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let c2 = coordinator.clone();
    let fs2 = fs.clone();
    let sub = tokio::spawn(async move {
        c2.request(fs2, source, "sub", test_options(), never_cancel(), |_| {})
            .await
            .unwrap()
    });
    let _ = first.await.unwrap();
    let full_report = full.await.unwrap();
    let sub_report = sub.await.unwrap();
    assert!(Arc::ptr_eq(&full_report, &sub_report));
    assert_eq!(
        fs.list_log().iter().filter(|p| p.is_empty()).count(),
        1,
        "queued whole-source scan should be reused"
    );

    // At most two sources scan at once across three sources.
    let source_a = create_source(&db, "cap-a", SourceKind::Local);
    let source_b = create_source(&db, "cap-b", SourceKind::Local);
    let source_c = create_source(&db, "cap-c", SourceKind::Local);
    let fs_a = Arc::new(FakeFs::new());
    let fs_b = Arc::new(FakeFs::new());
    let fs_c = Arc::new(FakeFs::new());
    for fs in [&fs_a, &fs_b, &fs_c] {
        let mut folder = FakeFolder::new(vec![ffile("", "v.mkv", 100, 1)]);
        folder.list_delay = Duration::from_millis(100);
        fs.set_folder_config("", folder);
    }
    let ca = coordinator.clone();
    let cb = coordinator.clone();
    let cc = coordinator.clone();
    let fa = fs_a.clone();
    let fb = fs_b.clone();
    let fc = fs_c.clone();
    let (ra, rb, rc) = tokio::join!(
        ca.request(fa, source_a, "", test_options(), never_cancel(), |_| {}),
        cb.request(fb, source_b, "", test_options(), never_cancel(), |_| {}),
        cc.request(fc, source_c, "", test_options(), never_cancel(), |_| {}),
    );
    assert!(
        ra.is_ok() && rb.is_ok() && rc.is_ok(),
        "a={:?} b={:?} c={:?}",
        ra.as_ref().err(),
        rb.as_ref().err(),
        rc.as_ref().err()
    );
    let starts: Vec<Instant> = [&fs_a, &fs_b, &fs_c]
        .iter()
        .map(|fs| fs.list_starts()[0].1)
        .collect();
    let mut sorted = starts.clone();
    sorted.sort();
    assert!(
        sorted[2].duration_since(sorted[0]) >= Duration::from_millis(80),
        "three sources must not all start at once: {sorted:?}"
    );
    drop(coordinator);
    drop(db);
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
}

#[tokio::test]
async fn scan_attachment_etag_change_updates_without_rewriting_identical_folder() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "attachments-identical", SourceKind::Local);
    fs.set_folder(
        "",
        vec![
            ffile("", "movie.mkv", 100, 1),
            ffile_etag("", "movie.srt", 10, 1, Some("v1")),
        ],
    );
    let first = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(first.files_new, 1);
    let rev = revision(&db);
    fs.set_folder(
        "",
        vec![
            ffile("", "movie.mkv", 100, 1),
            ffile_etag("", "movie.srt", 10, 1, Some("v1")),
        ],
    );
    let second = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(second.files_unchanged, 1);
    assert_eq!(second.files_new, 0);
    assert_eq!(revision(&db), rev);
    fs.set_folder(
        "",
        vec![
            ffile("", "movie.mkv", 100, 1),
            ffile_etag("", "movie.srt", 10, 1, Some("v2")),
        ],
    );
    let third = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(third.files_unchanged, 1);
    assert!(revision(&db) > rev);
    let stored = db.get_folder_attachments(source, "").unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].etag.as_deref(), Some("v2"));
}

#[tokio::test]
async fn scan_respects_depth_limit_for_backends_without_directory_identity() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "depth", SourceKind::Webdav);
    let mut path = String::new();
    for depth in 0..40 {
        let child = format!("d{depth}");
        fs.set_folder(
            &path,
            vec![fdir(&path, &child), {
                let mut file = ffile(&path, &format!("v{depth}.mkv"), 100, depth as i64);
                file.path = if path.is_empty() {
                    format!("v{depth}.mkv")
                } else {
                    format!("{path}/v{depth}.mkv")
                };
                file
            }],
        );
        path = if path.is_empty() {
            child
        } else {
            format!("{path}/{child}")
        };
    }
    fs.set_folder(&path, vec![ffile(&path, "deep.mkv", 100, 1)]);
    let options = ScanOptions {
        max_depth: 4,
        ..test_options()
    };
    let report = run_scan(&fs, &db, source, "", options).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    let max_depth_listed = fs
        .list_log()
        .iter()
        .map(|p| p.split('/').count())
        .max()
        .unwrap_or(0);
    assert_eq!(max_depth_listed, 4);
    assert_eq!(folder_locators(&db, source, ""), vec!["v0.mkv"]);
    assert_eq!(
        folder_locators(&db, source, "d0/d1/d2/d3"),
        vec!["d0/d1/d2/d3/v4.mkv"]
    );
    assert!(folder_locators(&db, source, "d0/d1/d2/d3/d4").is_empty());
}

#[tokio::test]
async fn scan_unmounted_root_after_not_found_aborts_without_marking_missing() {
    let db = memory_db();
    let source = create_source(&db, "unmount", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    fs.set_folder("", vec![fdir("", "a"), fdir("", "b")]);
    fs.set_folder("a", vec![ffile("a", "x.mkv", 100, 1)]);
    fs.set_folder("b", vec![ffile("b", "y.mkv", 100, 2)]);
    let first = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(first.files_new, 2);

    // Both child folders disappear and the second root listing is empty:
    // this is an unmount, not a deletion.
    fs.push_error("a", Some(FakeError::NotFound));
    fs.push_error("b", Some(FakeError::NotFound));
    fs.push_entries_override("", None);
    fs.push_entries_override("", Some(Vec::new()));
    let report = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Offline);
    assert_eq!(report.files_marked_missing, 0);
    assert_eq!(db.list_folder(source, "a").unwrap().len(), 1);
    assert_eq!(db.list_folder(source, "b").unwrap().len(), 1);

    // Child NotFound followed by an unreadable root is also offline.
    let source2 = create_source(&db, "unmount-root-error", SourceKind::Local);
    let fs2 = Arc::new(FakeFs::new());
    fs2.set_folder("", vec![fdir("", "c")]);
    fs2.set_folder("c", vec![ffile("c", "z.mkv", 100, 1)]);
    let _ = run_scan(&fs2, &db, source2, "", test_options()).await;
    fs2.push_error("c", Some(FakeError::NotFound));
    fs2.push_error("", Some(FakeError::NotFound));
    let report = run_scan(&fs2, &db, source2, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Offline);
    assert_eq!(db.list_folder(source2, "c").unwrap().len(), 1);
}

#[tokio::test]
async fn scan_scoped_deleted_folder_requires_nonempty_root_and_scoped_empty_marks_missing() {
    let db = memory_db();
    let source = create_source(&db, "scoped-empty-folder", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    fs.set_folder("", vec![fdir("", "电影"), fdir("", "keep")]);
    fs.set_folder("电影", vec![ffile("电影", "a.mkv", 100, 1)]);
    fs.set_folder("keep", vec![ffile("keep", "b.mkv", 100, 2)]);
    let _ = run_scan(&fs, &db, source, "", test_options()).await;

    // Scoped folder lists successfully but is empty: mark only its files missing.
    fs.set_folder("电影", Vec::new());
    let empty = run_scan(&fs, &db, source, "电影", test_options()).await;
    assert_eq!(empty.outcome, ScanOutcome::Completed);
    assert_eq!(empty.files_marked_missing, 1);
    assert!(!empty.empty_scan_skipped);
    let movie_id = db
        .list_folder(source, "keep")
        .unwrap()
        .into_iter()
        .find(|f| f.locator == "keep/b.mkv")
        .unwrap()
        .file_id;
    assert!(db.get_file_detail(movie_id).unwrap().is_some());

    // Deleted scoped folder with a readable but empty root is treated as offline.
    let source2 = create_source(&db, "scoped-deleted-empty-root", SourceKind::Local);
    fs.set_folder("", vec![fdir("", "scope")]);
    fs.set_folder("scope", vec![ffile("scope", "s.mkv", 100, 1)]);
    let _ = run_scan(&fs, &db, source2, "", test_options()).await;
    fs.remove_folder("scope");
    fs.set_folder("", Vec::new());
    let offline = run_scan(&fs, &db, source2, "scope", test_options()).await;
    assert_eq!(offline.outcome, ScanOutcome::Offline);
    assert_eq!(offline.files_marked_missing, 0);
}

#[tokio::test]
async fn scan_unauthorized_mid_scan_fails_immediately_and_cancels_remaining_folders() {
    let db = memory_db();
    let source = create_source(&db, "unauthorized-mid", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    fs.set_folder("", vec![fdir("", "a"), fdir("", "b"), fdir("", "c")]);
    fs.set_folder("a", Vec::new());
    fs.push_error("a", Some(FakeError::Unauthorized));
    fs.set_folder("b", Vec::new());
    fs.set_folder("c", Vec::new());
    let options = ScanOptions {
        max_concurrent_folders: 1,
        ..test_options()
    };
    let report = run_scan(&fs, &db, source, "", options).await;
    assert_eq!(report.outcome, ScanOutcome::Failed);
    assert_eq!(
        report.failure.as_ref().map(|f| f.kind),
        Some(ScanFailureKind::Unauthorized)
    );
    let source_after = db.get_source(source).unwrap().unwrap();
    assert_eq!(
        source_after.last_scan_status,
        Some(velox_model::library::ScanStatus::Failed)
    );
    assert!(!source_after.available);
    let log = fs.list_log();
    assert!(!log.iter().any(|p| p == "b"));
    assert!(!log.iter().any(|p| p == "c"));
}

#[tokio::test]
async fn scan_move_recognizes_old_file_already_marked_missing() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "missing-move", SourceKind::Local);
    let size = 2 * 1024 * 1024;
    let opts = ScanOptions {
        min_video_bytes: 1024 * 1024,
        ..test_options()
    };
    fs.set_folder("", vec![fdir("", "old")]);
    fs.set_folder("old", vec![ffile("old", "movie.mkv", size, 1000)]);
    let _ = run_scan(&fs, &db, source, "", opts.clone()).await;
    let old_id = file_id_for(&db, source, "old", "old/movie.mkv");
    let missing_scan = db.begin_scan(source).expect("mark missing");
    db.finish_scan(missing_scan.id, true, &[])
        .expect("finish missing");
    assert!(db
        .get_file_detail(old_id)
        .unwrap()
        .unwrap()
        .file
        .missing_since_epoch_sec
        .is_some());
    fs.set_folder("", vec![fdir("", "new")]);
    fs.set_folder("new", vec![ffile("new", "movie.mkv", size, 1001)]);
    let moved = run_scan(&fs, &db, source, "", opts).await;
    assert_eq!(moved.files_moved, 1);
    assert_eq!(moved.files_new, 0);
    assert_eq!(file_id_for(&db, source, "new", "new/movie.mkv"), old_id);
    assert!(db
        .get_file_detail(old_id)
        .unwrap()
        .unwrap()
        .file
        .missing_since_epoch_sec
        .is_none());
}

#[tokio::test]
async fn scan_empty_root_guard_keeps_attachments_and_removed_tvshow_resets_subtree() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "empty-attachments", SourceKind::Local);
    fs.set_folder("", vec![fdir("", "show")]);
    fs.set_folder(
        "show",
        vec![
            ffile("show", "a.mkv", 100, 1),
            ffile("show", "tvshow.nfo", 10, 1),
            ffile("show", "poster.jpg", 10, 1),
            fdir("show", "sub"),
        ],
    );
    fs.set_folder("show/sub", vec![ffile("show/sub", "b.mkv", 100, 2)]);
    let _ = run_scan(&fs, &db, source, "", test_options()).await;
    let id_a = file_id_for(&db, source, "show", "show/a.mkv");
    let id_b = file_id_for(&db, source, "show/sub", "show/sub/b.mkv");
    db.mark_match_attempted(&[id_a, id_b]).unwrap();

    // Empty root full scan is blocked and must not clear attachments.
    fs.set_folder("", Vec::new());
    let empty = run_scan(&fs, &db, source, "", test_options()).await;
    assert!(empty.empty_scan_skipped);
    assert!(db
        .get_folder_attachments(source, "show")
        .unwrap()
        .iter()
        .any(|a| a.name == "tvshow.nfo"));

    // Restore and remove all attachments and the NFO: deleted tvshow.nfo resets subtree.
    fs.set_folder("", vec![fdir("", "show")]);
    fs.set_folder(
        "show",
        vec![ffile("show", "a.mkv", 100, 1), fdir("show", "sub")],
    );
    let rescan = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(rescan.outcome, ScanOutcome::Completed);
    assert!(db
        .get_folder_attachments(source, "show")
        .unwrap()
        .is_empty());
    assert_eq!(
        db.get_file_detail(id_a).unwrap().unwrap().file.match_state,
        FileMatchState::Pending
    );
    assert_eq!(
        db.get_file_detail(id_b).unwrap().unwrap().file.match_state,
        FileMatchState::Pending
    );
}

#[tokio::test]
async fn scan_ignores_dot_prefixed_apple_and_hidden_files() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "dotfiles", SourceKind::Local);
    fs.set_folder(
        "",
        vec![
            ffile("", "._movie.nfo", 10, 1),
            ffile("", "._poster.jpg", 10, 1),
            ffile("", ".hidden.mkv", 100, 1),
            ffile("", "good.mkv", 100, 1),
            ffile("", "good.srt", 10, 1),
        ],
    );
    let report = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(report.files_new, 1);
    assert_eq!(folder_locators(&db, source, ""), vec!["good.mkv"]);
    let attachments = db.get_folder_attachments(source, "").unwrap();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].name, "good.srt");
}

#[tokio::test]
async fn scan_database_write_failure_marks_scan_failed_and_cancels_folders() {
    let id = std::process::id();
    let path = std::env::temp_dir().join(format!("velox_scan_write_fail_{id}.sqlite"));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    let db = Arc::new(VeloxDatabase::open(&path).expect("open db"));
    let source = create_source(&db, "write-fail", SourceKind::Local);
    let raw = rusqlite::Connection::open(&path).expect("raw open");
    raw.execute_batch(
        "CREATE TRIGGER fail_files BEFORE INSERT ON files
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .expect("trigger");
    let fs = Arc::new(FakeFs::new());
    fs.set_folder("", vec![fdir("", "v"), fdir("", "slow")]);
    fs.set_folder("v", vec![ffile("v", "a.mkv", 100, 1)]);
    let mut slow = FakeFolder::new(vec![ffile("slow", "s.mkv", 100, 1)]);
    slow.list_delay = Duration::from_secs(5);
    fs.set_folder_config("slow", slow);
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        scan_source(
            fs.clone(),
            db.clone(),
            source,
            "",
            ScanOptions {
                max_concurrent_folders: 2,
                ..test_options()
            },
            never_cancel(),
            |_| {},
        ),
    )
    .await
    .expect("scan should return promptly after database failure");
    assert!(matches!(
        result,
        Err(ScanError::Storage(_)) | Err(ScanError::TaskFailed(_))
    ));
    let stored = db.get_source(source).unwrap().unwrap();
    assert_eq!(
        stored.last_scan_status,
        Some(velox_model::library::ScanStatus::Failed)
    );
    let status: String = raw
        .query_row(
            "SELECT status FROM scans ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .expect("scan status");
    assert_eq!(status, "failed");
    drop(raw);
    drop(db);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
}

#[tokio::test]
async fn scan_whole_folder_move_confirms_without_stats_and_folder_stat_once() {
    let db = memory_db();
    let size = 2 * 1024 * 1024;
    let opts = ScanOptions {
        min_video_bytes: 1024 * 1024,
        ..test_options()
    };
    let fs = Arc::new(FakeFs::new());
    let source = create_source(&db, "folder-move-nostat", SourceKind::Local);
    fs.set_folder("", vec![fdir("", "old")]);
    fs.set_folder(
        "old",
        vec![
            ffile("old", "a.mkv", size, 1000),
            ffile("old", "b.mkv", size + 1, 1000),
        ],
    );
    let _ = run_scan(&fs, &db, source, "", opts.clone()).await;
    fs.set_folder("", vec![fdir("", "new")]);
    fs.remove_folder("old");
    fs.set_folder(
        "new",
        vec![
            ffile("new", "a.mkv", size, 1000),
            ffile("new", "b.mkv", size + 1, 1000),
        ],
    );
    let moved = run_scan(&fs, &db, source, "", opts.clone()).await;
    assert_eq!(moved.files_moved, 2);
    assert!(fs.stat_log().is_empty(), "stats={:?}", fs.stat_log());

    // Folder still listed as an entry, but folder stat returns NotFound:
    // one folder stat confirms every file inside it.
    let fs2 = Arc::new(FakeFs::new());
    let source2 = create_source(&db, "folder-move-stat-once", SourceKind::Local);
    fs2.set_folder("", vec![fdir("", "old")]);
    fs2.set_folder(
        "old",
        vec![
            ffile("old", "a.mkv", size, 1000),
            ffile("old", "b.mkv", size + 1, 1000),
        ],
    );
    let _ = run_scan(&fs2, &db, source2, "", opts.clone()).await;
    fs2.set_folder("", vec![fdir("", "old"), fdir("", "new")]);
    fs2.set_folder(
        "new",
        vec![
            ffile("new", "a.mkv", size, 1000),
            ffile("new", "b.mkv", size + 1, 1000),
        ],
    );
    fs2.push_error("old", Some(FakeError::NotFound));
    fs2.push_stat_error("old", Some(FakeError::NotFound));
    let moved2 = run_scan(&fs2, &db, source2, "", opts).await;
    assert_eq!(moved2.files_moved, 2);
    assert_eq!(
        fs2.stat_log().iter().filter(|p| *p == "old").count(),
        1,
        "stats={:?}",
        fs2.stat_log()
    );
    assert!(!fs2.stat_log().iter().any(|p| p.starts_with("old/")));
}

#[tokio::test]
async fn scan_file_stat_confirmation_limits_concurrency_to_four() {
    let db = memory_db();
    let size = 2 * 1024 * 1024;
    let opts = ScanOptions {
        min_video_bytes: 1024 * 1024,
        ..test_options()
    };
    let fs = Arc::new(FakeFs::new());
    let source = create_source(&db, "file-stat-concurrency", SourceKind::Local);
    fs.set_folder("", vec![fdir("", "old"), fdir("", "new")]);
    let mut old_entries = Vec::new();
    for index in 0..6 {
        old_entries.push(ffile("old", &format!("v{index}.mkv"), size + index, 1000));
    }
    fs.set_folder("old", old_entries);
    let _ = run_scan(&fs, &db, source, "", opts.clone()).await;
    fs.set_folder("", vec![fdir("", "old"), fdir("", "new")]);
    fs.set_folder("new", Vec::new());
    let mut new_entries = Vec::new();
    for index in 0..6 {
        new_entries.push(ffile("new", &format!("v{index}.mkv"), size + index, 1000));
        fs.push_stat_error(&format!("old/v{index}.mkv"), Some(FakeError::NotFound));
    }
    fs.set_folder("new", new_entries);
    fs.push_error("old", Some(FakeError::PermissionDenied));
    fs.set_stat_delay(Duration::from_millis(30));
    let moved = run_scan(&fs, &db, source, "", opts).await;
    assert_eq!(moved.files_moved, 6);
    assert_eq!(fs.stat_log().iter().filter(|p| *p == "old").count(), 1);
    let max_active = fs.stat_max_active();
    assert!((2..=4).contains(&max_active), "max_active={max_active}");
}

#[tokio::test]
async fn scan_queue_starts_discovered_child_before_slow_sibling_finishes() {
    let db = memory_db();
    let fs = Arc::new(FakeFs::new());
    let source = create_source(&db, "queue-not-by-level", SourceKind::Local);
    fs.set_folder("", vec![fdir("", "slow"), fdir("", "fast")]);
    let mut slow = FakeFolder::new(Vec::new());
    slow.list_delay = Duration::from_millis(600);
    fs.set_folder_config("slow", slow);
    fs.set_folder("fast", vec![fdir("fast", "child")]);
    fs.set_folder("fast/child", vec![ffile("fast/child", "v.mkv", 100, 1)]);
    let fs_scan = fs.clone();
    let db_scan = db.clone();
    let task = tokio::spawn(async move {
        scan_source(
            fs_scan,
            db_scan,
            source,
            "",
            ScanOptions {
                max_concurrent_folders: 2,
                ..test_options()
            },
            never_cancel(),
            |_| {},
        )
        .await
        .expect("scan")
    });
    assert!(
        wait_until(Duration::from_millis(300), || {
            fs.list_log().iter().any(|p| p == "fast/child")
        })
        .await,
        "discovered child must start before slow sibling finishes: {:?}",
        fs.list_log()
    );
    let report = task.await.unwrap();
    assert_eq!(report.files_new, 1);
}

#[tokio::test]
async fn scan_prefers_real_folder_then_sorted_symlinks_one_by_one() {
    let db = memory_db();
    let fs = Arc::new(FakeFs::new());
    let source = create_source(&db, "symlink-order", SourceKind::Local);
    fs.set_folder(
        "",
        vec![
            fdir("", "z_real"),
            fdir_symlink("", "link_b"),
            fdir_symlink("", "link_a"),
            fdir_symlink("", "a_alias"),
        ],
    );
    fs.set_identity("z_real", "real-id");
    fs.set_identity("a_alias", "real-id");
    fs.set_identity("link_a", "a-id");
    fs.set_identity("link_b", "b-id");
    fs.set_folder("z_real", vec![ffile("z_real", "one.mkv", 100, 1)]);
    fs.set_folder("a_alias", vec![ffile("a_alias", "one.mkv", 100, 1)]);
    fs.set_folder("link_a", vec![ffile("link_a", "two.mkv", 100, 2)]);
    fs.set_folder("link_b", vec![ffile("link_b", "three.mkv", 100, 3)]);
    let report = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    assert_eq!(
        fs.list_log(),
        vec!["", "z_real", "link_a", "link_b"],
        "real folder first, symlinks sorted and one by one"
    );
    assert_eq!(
        folder_locators(&db, source, "z_real"),
        vec!["z_real/one.mkv"]
    );
    assert!(db.list_folder(source, "a_alias").unwrap().is_empty());
}

#[tokio::test]
async fn scan_emits_finishing_stage_and_validates_scopes_consistently() {
    let db = memory_db();
    let coordinator = Arc::new(ScanCoordinator::new(db.clone()));
    let fs = Arc::new(FakeFs::new());
    let source = create_source(&db, "finishing-stage", SourceKind::Local);
    fs.set_folder("", vec![ffile("", "a.mkv", 100, 1)]);
    let stages: Arc<Mutex<Vec<ScanStage>>> = Arc::new(Mutex::new(Vec::new()));
    let stages_cb = stages.clone();
    let report = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        test_options(),
        never_cancel(),
        move |p| stages_cb.lock().unwrap().push(p.stage),
    )
    .await
    .expect("scan");
    assert_eq!(report.outcome, ScanOutcome::Completed);
    let recorded = stages.lock().unwrap().clone();
    let finishing = recorded
        .iter()
        .position(|stage| *stage == ScanStage::Finishing)
        .expect("Finishing stage must be emitted");
    let completed = recorded
        .iter()
        .position(|stage| *stage == ScanStage::Completed)
        .expect("Completed stage");
    assert!(finishing < completed);
    let invalid = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "../bad",
        test_options(),
        never_cancel(),
        |_| {},
    )
    .await;
    assert!(matches!(invalid, Err(ScanError::InvalidScope(_))));
    let invalid_coord = coordinator
        .request(fs, source, "../bad", test_options(), never_cancel(), |_| {})
        .await;
    assert!(matches!(invalid_coord, Err(ScanError::InvalidScope(_))));
}

#[tokio::test]
async fn coordinator_does_not_join_running_whole_source_for_smaller_scope() {
    let db = memory_db();
    let coordinator = Arc::new(ScanCoordinator::new(db.clone()));
    let source = create_source(&db, "coord-running-full", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    let mut blocking = FakeFolder::new(Vec::new());
    blocking.list_delay = Duration::from_millis(250);
    fs.set_folder_config("blocking", blocking);
    fs.set_folder("sub", vec![ffile("sub", "s.mkv", 100, 1)]);
    fs.set_folder("", vec![fdir("", "blocking"), fdir("", "sub")]);
    let c1 = coordinator.clone();
    let fs1 = fs.clone();
    let full = tokio::spawn(async move {
        c1.request(fs1, source, "", test_options(), never_cancel(), |_| {})
            .await
            .unwrap()
    });
    assert!(
        wait_until(Duration::from_secs(1), || {
            fs.list_log().iter().any(|p| p == "blocking")
        })
        .await
    );
    let sub = coordinator
        .request(
            fs.clone(),
            source,
            "sub",
            test_options(),
            never_cancel(),
            |_| {},
        )
        .await
        .unwrap();
    let full = full.await.unwrap();
    assert!(!Arc::ptr_eq(&full, &sub));
    assert_eq!(full.files_new, 1);
    assert_eq!(sub.files_new, 0);
    assert_eq!(sub.files_scanned, 1);
    assert_eq!(
        fs.list_log().iter().filter(|p| *p == "sub").count(),
        2,
        "smaller scope must run its own scan after the running full scan"
    );
}

#[tokio::test]
async fn coordinator_cancelling_one_waiter_keeps_the_shared_scan_for_the_other() {
    let db = memory_db();
    let coordinator = Arc::new(ScanCoordinator::new(db.clone()));
    let source = create_source(&db, "coord-cancel-one", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    let mut root = FakeFolder::new(vec![ffile("", "a.mkv", 100, 1)]);
    root.list_delay = Duration::from_secs(5);
    fs.set_folder_config("", root);
    let cancel_a = CancellationToken::new();
    let cancel_b = CancellationToken::new();
    let c1 = coordinator.clone();
    let fs1 = fs.clone();
    let cancel_a_cb = cancel_a.clone();
    let task_a = tokio::spawn(async move {
        c1.request(fs1, source, "", test_options(), cancel_a_cb, |_| {})
            .await
            .unwrap()
    });
    let c2 = coordinator.clone();
    let fs2 = fs.clone();
    let cancel_b_cb = cancel_b.clone();
    let task_b = tokio::spawn(async move {
        c2.request(fs2, source, "", test_options(), cancel_b_cb, |_| {})
            .await
            .unwrap()
    });
    assert!(
        wait_until(Duration::from_secs(1), || {
            fs.list_log().iter().any(|p| p.is_empty())
        })
        .await
    );
    tokio::time::sleep(Duration::from_millis(30)).await;
    cancel_a.cancel();
    let result_a = tokio::time::timeout(Duration::from_secs(3), task_a)
        .await
        .expect("cancelled waiter must return promptly")
        .expect("task a join");
    assert_eq!(result_a.outcome, ScanOutcome::Cancelled);
    assert!(
        !task_b.is_finished(),
        "cancelled waiter waited for the scan"
    );
    let result_b = tokio::time::timeout(Duration::from_secs(30), task_b)
        .await
        .expect("other waiter should still finish")
        .expect("task b join");
    assert_eq!(result_b.outcome, ScanOutcome::Completed);
    assert_eq!(result_b.files_new, 1);

    // Cancelling every waiter stops the underlying scan.
    let source2 = create_source(&db, "coord-cancel-all", SourceKind::Local);
    let fs2 = Arc::new(FakeFs::new());
    let mut root2 = FakeFolder::new(vec![ffile("", "a.mkv", 100, 1)]);
    root2.list_delay = Duration::from_millis(250);
    fs2.set_folder_config("", root2);
    let ca = CancellationToken::new();
    let cb = CancellationToken::new();
    let c1 = coordinator.clone();
    let fs_a = fs2.clone();
    let ca_cb = ca.clone();
    let t1 = tokio::spawn(async move {
        c1.request(fs_a, source2, "", test_options(), ca_cb, |_| {})
            .await
            .unwrap()
    });
    let c2 = coordinator.clone();
    let fs_b = fs2.clone();
    let cb_cb = cb.clone();
    let t2 = tokio::spawn(async move {
        c2.request(fs_b, source2, "", test_options(), cb_cb, |_| {})
            .await
            .unwrap()
    });
    assert!(
        wait_until(Duration::from_secs(1), || {
            fs2.list_log().iter().any(|p| p.is_empty())
        })
        .await
    );
    tokio::time::sleep(Duration::from_millis(30)).await;
    ca.cancel();
    cb.cancel();
    let ra = t1.await.unwrap();
    let rb = t2.await.unwrap();
    assert_eq!(ra.outcome, ScanOutcome::Cancelled);
    assert_eq!(rb.outcome, ScanOutcome::Cancelled);
    assert!(
        wait_until(Duration::from_secs(1), || {
            db.get_source(source2).unwrap().unwrap().last_scan_status
                == Some(velox_model::library::ScanStatus::Interrupted)
        })
        .await
    );
    assert!(db.get_source(source2).unwrap().unwrap().available);
}

#[tokio::test]
async fn coordinator_dropping_a_request_cancels_the_scan_and_frees_the_source() {
    let db = memory_db();
    let coordinator = Arc::new(ScanCoordinator::new(db.clone()));
    let source = create_source(&db, "coord-drop", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    let mut root = FakeFolder::new(vec![ffile("", "a.mkv", 100, 1)]);
    root.list_delay = Duration::from_millis(250);
    fs.set_folder_config("", root);
    let c1 = coordinator.clone();
    let fs1 = fs.clone();
    let handle = tokio::spawn(async move {
        c1.request(fs1, source, "", test_options(), never_cancel(), |_| {})
            .await
    });
    assert!(
        wait_until(Duration::from_secs(1), || {
            fs.list_log().iter().any(|p| p.is_empty())
        })
        .await
    );
    handle.abort();
    let _ = handle.await;
    assert!(
        wait_until(Duration::from_secs(1), || {
            db.get_source(source).unwrap().unwrap().last_scan_status
                == Some(velox_model::library::ScanStatus::Interrupted)
        })
        .await,
        "dropping the only waiter must cancel the underlying scan"
    );
    fs.update_folder("", |folder| folder.list_delay = Duration::ZERO);
    let report = tokio::time::timeout(
        Duration::from_secs(1),
        coordinator.request(fs, source, "", test_options(), never_cancel(), |_| {}),
    )
    .await
    .expect("source must be released for the next scan")
    .unwrap();
    assert_eq!(report.outcome, ScanOutcome::Completed);
    assert_eq!(report.files_new, 1);
}

#[tokio::test]
async fn coordinator_converts_task_panic_to_error_and_releases_source() {
    let db = memory_db();
    let coordinator = Arc::new(ScanCoordinator::new(db.clone()));
    let source = create_source(&db, "coord-panic", SourceKind::Local);
    let fs = Arc::new(FakeFs::new());
    fs.set_folder("", vec![ffile("", "a.mkv", 100, 1)]);
    fs.set_panic_list("");
    let result = tokio::time::timeout(
        Duration::from_millis(800),
        coordinator.request(fs, source, "", test_options(), never_cancel(), |_| {}),
    )
    .await
    .expect("panicking scan must not hang");
    assert!(matches!(result, Err(ScanError::TaskFailed(_))));
    let fs2 = Arc::new(FakeFs::new());
    fs2.set_folder("", vec![ffile("", "a.mkv", 100, 1)]);
    let report = tokio::time::timeout(
        Duration::from_secs(1),
        coordinator.request(fs2, source, "", test_options(), never_cancel(), |_| {}),
    )
    .await
    .expect("next scan must not be stuck behind the panic")
    .unwrap();
    assert_eq!(report.outcome, ScanOutcome::Completed);
    assert_eq!(report.files_new, 1);
}

#[tokio::test]
async fn unchanged_attachment_only_rescan_updates_last_scan_time_without_revision() {
    let fs = Arc::new(FakeFs::new());
    let db = memory_db();
    let source = create_source(&db, "attachment-time", SourceKind::Local);
    fs.set_folder("", vec![ffile("", "movie.srt", 10, 1)]);
    let first = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(first.outcome, ScanOutcome::Completed);
    let rev = revision(&db);
    let first_time = db
        .get_source(source)
        .unwrap()
        .unwrap()
        .last_scan_at_epoch_sec
        .expect("first scan timestamp");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let second = run_scan(&fs, &db, source, "", test_options()).await;
    assert_eq!(second.outcome, ScanOutcome::Completed);
    let second_time = db
        .get_source(source)
        .unwrap()
        .unwrap()
        .last_scan_at_epoch_sec
        .expect("second scan timestamp");
    assert!(second_time > first_time, "last_scan_at should advance");
    assert_eq!(
        revision(&db),
        rev,
        "unchanged rescan must not bump revision"
    );
}

/// A stored file that changed and is being downloaded again is hidden, however
/// the listing splits the file and its `.aria2` sidecar into batches.
#[tokio::test]
async fn sidecar_in_a_later_batch_still_hides_a_changed_file() {
    for (listing_batch, batch_max_files) in [(100, 500), (1, 500), (1, 1)] {
        let fs = Arc::new(FakeFs::new());
        let db = memory_db();
        let source = create_source(&db, "sidecar-late", SourceKind::Local);
        // A second video keeps the empty-scan guard out of the way.
        let other = ffile("", "other.mkv", 100, 10);
        fs.set_folder("", vec![ffile("", "show.mkv", 100, 10), other.clone()]);
        let options = ScanOptions {
            batch_max_files,
            min_video_bytes: 100,
            ..test_options()
        };
        run_scan(&fs, &db, source, "", options.clone()).await;

        let mut folder = FakeFolder::new(vec![
            ffile("", "show.mkv", 200, 20),
            ffile("", "show.mkv.aria2", 5, 20),
            other,
        ]);
        folder.batch_size = listing_batch;
        fs.set_folder_config("", folder);
        let report = run_scan(&fs, &db, source, "", options).await;
        assert_eq!(
            report.files_marked_missing, 1,
            "listing batch {listing_batch}, write batch {batch_max_files}"
        );
    }
}

/// A missing file that reappears with its `.aria2` sidecar is still downloading:
/// it stays missing even when the file was stored before the sidecar arrived.
#[tokio::test]
async fn sidecar_keeps_a_returning_file_missing() {
    for (listing_batch, batch_max_files) in [(100, 500), (1, 500), (1, 1)] {
        let fs = Arc::new(FakeFs::new());
        let db = memory_db();
        let source = create_source(&db, "sidecar-return", SourceKind::Local);
        let other = ffile("", "other.mkv", 100, 10);
        fs.set_folder("", vec![ffile("", "show.mkv", 100, 10), other.clone()]);
        let options = ScanOptions {
            batch_max_files,
            min_video_bytes: 100,
            ..test_options()
        };
        run_scan(&fs, &db, source, "", options.clone()).await;
        let id = file_id_for(&db, source, "", "show.mkv");
        fs.set_folder("", vec![other.clone()]);
        run_scan(&fs, &db, source, "", options.clone()).await;

        let mut folder = FakeFolder::new(vec![
            ffile("", "show.mkv", 200, 20),
            ffile("", "show.mkv.aria2", 5, 20),
            other,
        ]);
        folder.batch_size = listing_batch;
        fs.set_folder_config("", folder);
        run_scan(&fs, &db, source, "", options).await;
        let detail = db.get_file_detail(id).expect("detail").expect("row kept");
        assert!(
            detail.file.missing_since_epoch_sec.is_some(),
            "listing batch {listing_batch}, write batch {batch_max_files}"
        );
    }
}
