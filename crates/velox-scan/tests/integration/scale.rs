use crate::support;

use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{fdir, ffile, FakeFs};
use tokio_util::sync::CancellationToken;
use velox_model::library::{SourceInput, SourceKind};
use velox_scan::{scan_source, ScanOptions, ScanOutcome};
use velox_storage::VeloxDatabase;
use velox_test_support::ScratchDir;

#[ignore]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scale_100k_videos_5000_folders_first_and_second_scan() {
    let dir = ScratchDir::new(env!("CARGO_TARGET_TMPDIR"), "velox_scan_scale");
    let path = dir.db();
    let db = Arc::new(VeloxDatabase::open(&path).expect("open scale db"));
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "scale".to_string(),
            address: "/fictional/scale".to_string(),
            options: String::new(),
            credential_ref: None,
        })
        .expect("create source")
        .id;
    let fs = Arc::new(FakeFs::new());
    let folder_count = 5000_usize;
    let files_per_folder = 20_usize;
    let size = 2 * 1024 * 1024_u64;
    let mut root_entries = Vec::with_capacity(folder_count);
    for folder_index in 0..folder_count {
        let folder = format!("d{folder_index:05}");
        root_entries.push(fdir("", &folder));
        let mut entries = Vec::with_capacity(files_per_folder);
        for file_index in 0..files_per_folder {
            entries.push(ffile(
                &folder,
                &format!("v{file_index:02}.mkv"),
                size,
                1_700_000_000 + file_index as i64,
            ));
        }
        fs.set_folder(&folder, entries);
    }
    fs.set_folder("", root_entries);
    let options = ScanOptions::default();
    let first_started = Instant::now();
    let first = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        options.clone(),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("first scale scan");
    let first_elapsed = first_started.elapsed();
    assert_eq!(first.outcome, ScanOutcome::Completed);
    assert_eq!(first.files_new, (folder_count * files_per_folder) as u64);
    assert_eq!(first.folders_scanned, (folder_count + 1) as u64);

    let second_started = Instant::now();
    let second = scan_source(
        fs,
        db.clone(),
        source,
        "",
        options,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("second scale scan");
    let second_elapsed = second_started.elapsed();
    assert_eq!(second.outcome, ScanOutcome::Completed);
    assert_eq!(second.files_new, 0);
    assert_eq!(second.files_changed, 0);
    assert_eq!(
        second.files_unchanged,
        (folder_count * files_per_folder) as u64
    );
    assert_eq!(second.files_moved, 0);
    assert_eq!(second.files_marked_missing, 0);
    eprintln!(
        "scale: 100000 videos in 5000 folders, first={:.3}s, second={:.3}s (all unchanged)",
        first_elapsed.as_secs_f64(),
        second_elapsed.as_secs_f64()
    );
    if !cfg!(debug_assertions) {
        assert!(
            second_elapsed < Duration::from_secs(10),
            "second scan took {second_elapsed:?}"
        );
    }
    drop(db);
}

#[ignore]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scale_100k_videos_top_folder_rename_zero_stats() {
    let dir = ScratchDir::new(env!("CARGO_TARGET_TMPDIR"), "velox_scan_rename_scale");
    let path = dir.db();
    let db = Arc::new(VeloxDatabase::open(&path).expect("open scale db"));
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "rename-scale".to_string(),
            address: "/fictional/rename-scale".to_string(),
            options: String::new(),
            credential_ref: None,
        })
        .expect("create source")
        .id;
    let fs = Arc::new(FakeFs::new());
    let count = 100_000_usize;
    let base_size = 2 * 1024 * 1024_u64;
    let mut old_entries = Vec::with_capacity(count);
    for index in 0..count {
        old_entries.push(ffile(
            "old",
            &format!("v{index:06}.mkv"),
            base_size + index as u64,
            1_700_000_000,
        ));
    }
    fs.set_folder("old", old_entries);
    fs.set_folder("", vec![fdir("", "old")]);
    let options = ScanOptions::default();
    let first = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        options.clone(),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("first rename-scale scan");
    assert_eq!(first.files_new, count as u64);

    let mut new_entries = Vec::with_capacity(count);
    for index in 0..count {
        new_entries.push(ffile(
            "new",
            &format!("v{index:06}.mkv"),
            base_size + index as u64,
            1_700_000_000,
        ));
    }
    fs.set_folder("new", new_entries);
    fs.remove_folder("old");
    fs.set_folder("", vec![fdir("", "new")]);
    fs.clear_logs();
    let started = Instant::now();
    let second = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        options,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("second rename-scale scan");
    let elapsed = started.elapsed();
    assert_eq!(second.outcome, ScanOutcome::Completed);
    assert_eq!(second.files_moved, count as u64);
    assert_eq!(second.files_new, 0);
    assert_eq!(second.files_marked_missing, 0);
    assert!(
        fs.stat_log().is_empty(),
        "top folder rename must not stat old files: {} stats",
        fs.stat_log().len()
    );
    eprintln!(
        "scale rename: 100000 files moved by top folder rename in {:.3}s, stats={}",
        elapsed.as_secs_f64(),
        fs.stat_log().len()
    );
    if !cfg!(debug_assertions) {
        assert!(
            elapsed <= Duration::from_secs(6),
            "top folder rename took {elapsed:?}"
        );
    }
    drop(db);
}

#[ignore]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scale_5000_folders_nfo_and_image_rescan_writes_nothing() {
    let dir = ScratchDir::new(env!("CARGO_TARGET_TMPDIR"), "velox_scan_attach_scale");
    let path = dir.db();
    let db = Arc::new(VeloxDatabase::open(&path).expect("open scale db"));
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "attach-scale".to_string(),
            address: "/fictional/attach-scale".to_string(),
            options: String::new(),
            credential_ref: None,
        })
        .expect("create source")
        .id;
    let fs = Arc::new(FakeFs::new());
    let folder_count = 5000_usize;
    let mut root = Vec::with_capacity(folder_count);
    for index in 0..folder_count {
        let folder = format!("f{index:05}");
        root.push(fdir("", &folder));
        fs.set_folder(
            &folder,
            vec![
                ffile(&folder, "info.nfo", 100, 1_700_000_000),
                ffile(&folder, "poster.jpg", 200, 1_700_000_000),
            ],
        );
    }
    fs.set_folder("", root);
    let options = ScanOptions::default();
    let first = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        options.clone(),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("first attachment scale scan");
    assert_eq!(first.outcome, ScanOutcome::Completed);
    assert_eq!(first.files_new, 0);
    let revision = db.get_library_page(&Default::default()).unwrap().revision;
    let raw = rusqlite::Connection::open(&path).expect("raw open");
    let data_version_before: i64 = raw
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .expect("data version before");
    let started = Instant::now();
    let second = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        options,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("second attachment scale scan");
    let elapsed = started.elapsed();
    assert_eq!(second.outcome, ScanOutcome::Completed);
    assert_eq!(second.files_new, 0);
    assert_eq!(second.files_changed, 0);
    assert_eq!(second.files_scanned, 0);
    let data_version_after: i64 = raw
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .expect("data version after");
    assert_eq!(
        data_version_after, data_version_before,
        "unchanged attachment-only rescan must not write to SQLite"
    );
    assert_eq!(
        db.get_library_page(&Default::default()).unwrap().revision,
        revision
    );
    eprintln!(
        "scale attachments: 5000 folders NFO+image rescanned in {:.3}s with zero writes",
        elapsed.as_secs_f64()
    );
    drop(raw);
    drop(db);
}

#[ignore]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scale_1m_videos_50000_folders_second_scan() {
    let dir = ScratchDir::new(env!("CARGO_TARGET_TMPDIR"), "velox_scan_scale_1m");
    let path = dir.db();
    let db = Arc::new(VeloxDatabase::open(&path).expect("open scale 1m db"));
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "scale-1m".to_string(),
            address: "/fictional/scale-1m".to_string(),
            options: String::new(),
            credential_ref: None,
        })
        .expect("create source")
        .id;

    let folder_count = 50_000_usize;
    let files_per_folder = 20_usize;
    let total_files = folder_count * files_per_folder;
    let size = 2 * 1024 * 1024_u64;

    // Seed 1,000,000 existing rows directly so setup stays fast, then run a real incremental scan.
    {
        let mut raw = rusqlite::Connection::open(&path).expect("open raw sqlite");
        let tx = raw.transaction().expect("begin seed tx");
        tx.execute(
            "UPDATE sources SET available = 1, last_scan_status = 'completed' WHERE id = ?1",
            rusqlite::params![source as i64],
        )
        .expect("mark source ready");
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO files (
                        source_id, locator, folder, size_bytes, modified_at_epoch_sec, etag,
                        first_seen_at_epoch_sec, seen_in_scan, probed, in_library
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1700000000, 1, 0, 1)",
                )
                .expect("prepare seed insert");
            for folder_index in 0..folder_count {
                let folder = format!("d{folder_index:05}");
                for file_index in 0..files_per_folder {
                    let locator = format!("{folder}/v{file_index:02}.mkv");
                    let etag = format!("etag-{locator}-{size}");
                    stmt.execute(rusqlite::params![
                        source as i64,
                        locator,
                        folder,
                        size as i64,
                        1_700_000_000 + file_index as i64,
                        etag,
                    ])
                    .expect("insert seed file");
                }
            }
        }
        // Raw inserts queued 1M rows in search_dirty; clear them so the benchmark
        // measures the incremental scan itself rather than indexing the seed data.
        tx.execute("DELETE FROM search_dirty", [])
            .expect("clear seed search_dirty");
        tx.commit().expect("commit seed tx");
    }

    let fs = Arc::new(FakeFs::new());
    let mut root_entries = Vec::with_capacity(folder_count);
    for folder_index in 0..folder_count {
        let folder = format!("d{folder_index:05}");
        root_entries.push(fdir("", &folder));
        let mut entries = Vec::with_capacity(files_per_folder);
        for file_index in 0..files_per_folder {
            entries.push(ffile(
                &folder,
                &format!("v{file_index:02}.mkv"),
                size,
                1_700_000_000 + file_index as i64,
            ));
        }
        fs.set_folder(&folder, entries);
    }
    fs.set_folder("", root_entries);

    let options = ScanOptions::default();
    let started = Instant::now();
    let report = scan_source(
        fs,
        db.clone(),
        source,
        "",
        options,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("1m unchanged scan");
    let elapsed = started.elapsed();

    assert_eq!(report.outcome, ScanOutcome::Completed);
    assert_eq!(report.files_new, 0);
    assert_eq!(report.files_changed, 0);
    assert_eq!(report.files_unchanged, total_files as u64);
    assert_eq!(report.files_moved, 0);
    assert_eq!(report.files_marked_missing, 0);
    assert_eq!(report.folders_scanned, (folder_count + 1) as u64);
    eprintln!(
        "scale 1M: {} videos in {} folders, incremental={:.3}s (all unchanged)",
        total_files,
        folder_count,
        elapsed.as_secs_f64()
    );
    if !cfg!(debug_assertions) {
        assert!(
            elapsed < Duration::from_secs(10),
            "1M incremental scan took {elapsed:?}"
        );
    }
    drop(db);
}
