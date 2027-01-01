//! The mark a source gets when a scan of all of it has first finished.

use crate::common;

use common::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use velox_library::{LibraryPipeline, RunReport};
use velox_model::library::{ScanStatus, SourceInput, SourceKind};
use velox_scan::ScanOutcome;
use velox_storage::VeloxDatabase;
use velox_test_support::{start_server, FakeError, FakeFolder, FakeFs, ScratchDir, TestServer};

const FOLDER: &str = "Harbor Film (2020)";

fn one_movie() -> Arc<FakeFs> {
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &[FOLDER]);
    folder_with(&fs, FOLDER, &[("Harbor Film (2020).mkv", 100)], &[]);
    fs
}

fn unreachable_fs() -> Arc<FakeFs> {
    let fs = Arc::new(FakeFs::new());
    let mut root = FakeFolder::new(Vec::new());
    root.errors = (0..20).map(|_| Some(FakeError::ConnectionReset)).collect();
    fs.set_folder_config("", root);
    fs
}

/// A title service that does not answer while `held` is set.
async fn held_tmdb(held: Arc<AtomicBool>) -> TestServer {
    let answer =
        catalog_handler(Catalog::default().movie(FixtureMovie::new(901, "Harbor Film", 2020)));
    start_server(move |request| {
        // The other workers carry on while this one waits.
        tokio::task::block_in_place(|| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while held.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        answer(request)
    })
    .await
}

fn pipeline(db: &Arc<VeloxDatabase>, server: &TestServer) -> Arc<LibraryPipeline> {
    let pipeline = LibraryPipeline::new(Arc::clone(db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(server)));
    pipeline
}

fn marked(db: &VeloxDatabase, source: u64) -> bool {
    let stored = db.get_source(source).unwrap().unwrap();
    stored.first_full_scan_at_epoch_sec.is_some()
}

async fn scan(
    pipeline: &Arc<LibraryPipeline>,
    fs: &Arc<FakeFs>,
    source: u64,
    scope: &str,
) -> RunReport {
    pipeline
        .run(source, fs.clone(), scope, CancellationToken::new(), |_| {})
        .await
        .unwrap()
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn listing_alone_does_not_mark_and_recognizing_does() {
    let held = Arc::new(AtomicBool::new(true));
    let server = held_tmdb(held.clone()).await;
    let db = memory_db();
    let source = create_source(&db);
    let pipeline = pipeline(&db, &server);
    let fs = one_movie();
    let running = {
        let (pipeline, fs) = (pipeline.clone(), fs.clone());
        tokio::spawn(async move { scan(&pipeline, &fs, source, "").await })
    };
    until("the folders to be listed", || {
        let stored = db.get_source(source).unwrap().unwrap();
        stored.last_scan_status == Some(ScanStatus::Completed)
    })
    .await;
    assert!(!marked(&db, source));
    held.store(false, Ordering::SeqCst);
    assert_eq!(running.await.unwrap().scan.outcome, ScanOutcome::Completed);
    assert!(marked(&db, source));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_scan_that_is_cancelled_does_not_mark() {
    let held = Arc::new(AtomicBool::new(true));
    let server = held_tmdb(held.clone()).await;
    let db = memory_db();
    let source = create_source(&db);
    let pipeline = pipeline(&db, &server);
    let cancel = CancellationToken::new();
    let running = {
        let (pipeline, fs, cancel) = (pipeline.clone(), one_movie(), cancel.clone());
        tokio::spawn(async move { pipeline.run(source, fs, "", cancel, |_| {}).await })
    };
    until("the folders to be listed", || {
        let stored = db.get_source(source).unwrap().unwrap();
        stored.last_scan_status == Some(ScanStatus::Completed)
    })
    .await;
    cancel.cancel();
    let report = running.await.unwrap().unwrap();
    assert_eq!(report.scan.outcome, ScanOutcome::Cancelled);
    held.store(false, Ordering::SeqCst);
    // The job winds down after its caller has been answered.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!marked(&db, source));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_scan_neither_marks_nor_unmarks() {
    let server = held_tmdb(Arc::default()).await;
    let db = memory_db();
    let source = create_source(&db);
    let pipeline = pipeline(&db, &server);
    let failed = scan(&pipeline, &unreachable_fs(), source, "").await;
    assert_ne!(failed.scan.outcome, ScanOutcome::Completed);
    assert!(!marked(&db, source));

    scan(&pipeline, &one_movie(), source, "").await;
    assert!(marked(&db, source));
    let failed = scan(&pipeline, &unreachable_fs(), source, "").await;
    assert_ne!(failed.scan.outcome, ScanOutcome::Completed);
    assert!(marked(&db, source));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scanning_one_folder_does_not_mark() {
    let server = held_tmdb(Arc::default()).await;
    let db = memory_db();
    let source = create_source(&db);
    let pipeline = pipeline(&db, &server);
    let report = scan(&pipeline, &one_movie(), source, FOLDER).await;
    assert_eq!(report.scan.outcome, ScanOutcome::Completed);
    assert!(!marked(&db, source));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_empty_source_counts_as_scanned() {
    let server = held_tmdb(Arc::default()).await;
    let db = memory_db();
    let source = create_source(&db);
    let pipeline = pipeline(&db, &server);
    let fs = Arc::new(FakeFs::new());
    fs.set_folder("", Vec::new());
    let report = scan(&pipeline, &fs, source, "").await;
    assert_eq!(report.scan.outcome, ScanOutcome::Completed);
    assert!(marked(&db, source));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_mark_outlives_removal_and_reopening_but_not_the_titles() {
    let server = held_tmdb(Arc::default()).await;
    let dir = ScratchDir::new(env!("CARGO_TARGET_TMPDIR"), "first-full-scan");
    let path = dir.db();
    let input = SourceInput {
        kind: SourceKind::Local,
        name: "test".into(),
        address: "/fictional/library".into(),
        options: String::new(),
        credential_ref: None,
    };
    let db = Arc::new(VeloxDatabase::open(&path).unwrap());
    let source = db.create_source(&input).unwrap().id;
    scan(&pipeline(&db, &server), &one_movie(), source, "").await;
    drop(db);

    let db = VeloxDatabase::open(&path).unwrap();
    assert!(marked(&db, source));
    // Removing keeps the files, so adding the same place again keeps both.
    db.remove_source(source).unwrap();
    assert_eq!(db.create_source(&input).unwrap().id, source);
    assert!(marked(&db, source));
    // Purging deletes the titles and the mark with them.
    db.remove_source(source).unwrap();
    assert!(db.purge_source(source).unwrap());
    let again = db.create_source(&input).unwrap().id;
    assert!(!marked(&db, again));
}
