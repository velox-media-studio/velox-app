use crate::common;

use std::sync::Arc;
use std::time::Instant;

use common::*;
use velox_model::library::{ScannedFile, SourceKind};
use velox_protocol::MediaSource;
use velox_sources::*;

async fn measure_folder_with(count: usize) -> DurationReport {
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let name = format!("剧集 第{index}集.mkv");
        let path = format!("dir/{}", name);
        entries.push(make_file(
            &name,
            &path,
            (index as u64) % 4096,
            Some(1_700_000_000),
        ));
    }
    fs.set_dir("dir", entries);
    let db = memory_db();
    let factory = TestFactory::new();
    factory.set_default(fs);
    let clock_arc: Arc<dyn Clock> = Arc::new(clock);
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        clock_arc,
        factory,
    );
    let source_id = add_source(
        &db,
        SourceKind::Webdav,
        "Perf",
        "https://perf.example/dav/",
        "",
        None,
        &[],
    )
    .id;
    let scan = db.begin_scan(source_id).unwrap();
    let scanned: Vec<ScannedFile> = (0..count)
        .map(|index| ScannedFile {
            locator: format!("dir/剧集 第{index}集.mkv"),
            size_bytes: (index as u64) % 4096,
            modified_at_epoch_sec: Some(1_700_000_000),
            etag: None,
        })
        .collect();
    for chunk in scanned.chunks(5000) {
        db.write_scan_batch(scan.id, chunk).unwrap();
    }
    db.finish_scan(scan.id, true, &[]).unwrap();
    // Warm up connection check/status before timing the folder merge+sort.
    let mut warm = manager
        .open_folder(source_id, "dir", FolderQuery::default())
        .await
        .unwrap();
    let _ = warm.next().await.unwrap().unwrap();
    drop(warm);

    let started = Instant::now();
    let mut cursor = manager
        .open_folder(source_id, "dir", FolderQuery::default())
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    let elapsed = started.elapsed();
    assert_eq!(snapshot.entries.len(), count);
    assert!(snapshot.entries[0].file_id.is_some());
    DurationReport { elapsed }
}

struct DurationReport {
    elapsed: std::time::Duration,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn perf_5000_files_merge_and_sort_under_50ms_release() {
    let _limit = time_limit();
    if cfg!(debug_assertions) {
        eprintln!("skipping perf threshold in debug build; run with --release");
        return;
    }
    let report = measure_folder_with(5000).await;
    eprintln!("5000 files merge+sort: {:?}", report.elapsed);
    assert!(
        report.elapsed.as_millis() <= 50,
        "5000 files took {:?}",
        report.elapsed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn perf_50000_files_merge_and_sort_under_600ms_release() {
    let _limit = time_limit();
    if cfg!(debug_assertions) {
        eprintln!("skipping perf threshold in debug build; run with --release");
        return;
    }
    let report = measure_folder_with(50_000).await;
    eprintln!("50000 files merge+sort: {:?}", report.elapsed);
    assert!(
        report.elapsed.as_millis() <= 600,
        "50000 files took {:?}",
        report.elapsed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn perf_online_file_system_read_overhead_under_5us() {
    let _limit = time_limit();
    if cfg!(debug_assertions) {
        eprintln!("skipping perf overhead threshold in debug build; run with --release");
        return;
    }
    let dir = TempDir::new("perf-read-overhead");
    let movie = dir.path.join("movie.bin");
    std::fs::write(&movie, vec![7u8; 4096]).unwrap();
    let path = dir.path.display().to_string();
    let db = memory_db();
    let manager = SourceManager::new(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        RealClock::boxed(),
    );
    let connection = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap();
    let source = connection.save("Local", false, &[]).await.unwrap();
    let fs = manager.file_system(source.id);
    let mut listing = fs.list("").await.unwrap();
    let _ = listing.next_batch().await;
    drop(listing);

    let direct = velox_protocol::LocalFileSource::open(&movie).await.unwrap();
    let managed = manager.open_media(source.id, "movie.bin").await.unwrap();
    for _ in 0..100 {
        let _ = direct.read_at(0, 1024).await.unwrap();
        let _ = managed.read_at(0, 1024).await.unwrap();
    }
    let iterations = 10_000usize;
    let direct_started = Instant::now();
    for _ in 0..iterations {
        let data = direct.read_at(0, 1024).await.unwrap();
        assert_eq!(data.len(), 1024);
    }
    let direct_elapsed = direct_started.elapsed();
    let managed_started = Instant::now();
    for _ in 0..iterations {
        let data = managed.read_at(0, 1024).await.unwrap();
        assert_eq!(data.len(), 1024);
    }
    let managed_elapsed = managed_started.elapsed();
    let overhead_ns =
        managed_elapsed.saturating_sub(direct_elapsed).as_nanos() / iterations as u128;
    eprintln!(
        "10000 reads: direct={direct_elapsed:?} managed={managed_elapsed:?} overhead={overhead_ns}ns/op"
    );
    assert!(
        overhead_ns < 5_000,
        "managed read overhead {overhead_ns}ns exceeded 5us"
    );
}
