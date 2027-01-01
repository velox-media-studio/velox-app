use crate::common;

use common::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use velox_library::{LibraryPipeline, LibraryProgress, LibraryStage};
use velox_model::library::LibraryQuery;
use velox_test_support::{ffile, FakeFolder, FakeFs};

fn fixture_catalog() -> Catalog {
    Catalog::default()
        .movie(FixtureMovie::new(801, "Harbor Film", 2020))
        .movie(FixtureMovie::new(802, "Second Film", 2021))
        .movie(FixtureMovie::new(804, "Nfo Film", 2020))
        .show(
            FixtureShow::new(803, "Quiet Signal", 2020)
                .season(0, 1)
                .season(1, 2),
        )
        .show(
            FixtureShow::new(805, "Daily Journal", 2024)
                .season_with_dates(1, &[Some("2024-01-02"), Some("2024-01-09")]),
        )
}

fn fixture_fs() -> Arc<FakeFs> {
    let fs = Arc::new(FakeFs::new());
    root_folders(
        &fs,
        &[
            "Harbor Film (2020)",
            "Second Film (2021)",
            "Quiet Signal",
            "Daily Journal",
            "Mystery Show",
            "Nfo Film (2020)",
        ],
    );
    folder_with(
        &fs,
        "Harbor Film (2020)",
        &[("Harbor Film (2020).mkv", 100)],
        &[],
    );
    folder_with(
        &fs,
        "Second Film (2021)",
        &[("Second Film (2021).mkv", 100)],
        &[],
    );
    fs.set_folder(
        "Quiet Signal",
        vec![velox_test_support::fdir("Quiet Signal", "Season 1")],
    );
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![
            ffile("Quiet Signal/Season 1", "Quiet Signal S01E01.mkv", 100, 100),
            ffile("Quiet Signal/Season 1", "Quiet Signal SP01.mkv", 100, 100),
        ],
    );
    folder_with(
        &fs,
        "Daily Journal",
        &[("Daily Journal 2024-01-09.mkv", 100)],
        &[],
    );
    folder_with(
        &fs,
        "Mystery Show",
        &[("Mystery Show S01E01.mkv", 100)],
        &[],
    );
    folder_with(
        &fs,
        "Nfo Film (2020)",
        &[("Nfo Film (2020).mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Nfo Film</title><tmdbid>804</tmdbid><year>2020</year></movie>",
        )],
    );
    fs
}

#[tokio::test]
async fn progress_is_monotonic_and_slow_callback_does_not_block() {
    let catalog = fixture_catalog();
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = fixture_fs();
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let events: Arc<Mutex<Vec<LibraryProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    // The callback is stuck until `run` has returned. A pipeline that waited
    // for it would only get here after the callback gave up.
    let (release, released) = std::sync::mpsc::channel::<()>();
    let gave_up = Arc::new(AtomicBool::new(false));
    let gave_up_clone = Arc::clone(&gave_up);
    let report = pipeline
        .run(source, fs, "", CancellationToken::new(), move |progress| {
            if released.recv_timeout(Duration::from_secs(30)) == Err(RecvTimeoutError::Timeout) {
                gave_up_clone.store(true, Ordering::SeqCst);
            }
            events_clone.lock().unwrap().push(progress);
        })
        .await
        .unwrap();
    assert!(
        !gave_up.load(Ordering::SeqCst),
        "slow callback blocked the pipeline"
    );
    drop(release);
    assert_eq!(report.scan.outcome, velox_scan::ScanOutcome::Completed);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let done = events
            .lock()
            .unwrap()
            .last()
            .is_some_and(|event| event.stage == LibraryStage::Completed);
        if done || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let events = events.lock().unwrap().clone();
    assert!(!events.is_empty());
    let mut last_total = 0;
    let mut last_done = 0;
    for event in &events {
        assert!(event.files_total >= last_total);
        assert!(event.files_done >= last_done);
        last_total = event.files_total;
        last_done = event.files_done;
    }
    let last = events.last().unwrap();
    assert_eq!(last.stage, LibraryStage::Completed);
    assert!(last.listing_done);
    assert_eq!(last.files_done, last.files_total);
    assert!(last.files_total >= 4);
}

#[tokio::test]
async fn first_scan_matches_while_listing_is_still_running() {
    let catalog = Catalog::default().movie(FixtureMovie::new(811, "Harbor Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Harbor Film (2020)", "Slow Folder"]);
    folder_with(
        &fs,
        "Harbor Film (2020)",
        &[("Harbor Film (2020).mkv", 100)],
        &[],
    );
    let mut slow = FakeFolder::new(vec![ffile("Slow Folder", "other.mkv", 100, 100)]);
    slow.list_delay = Duration::from_millis(350);
    fs.set_folder_config("Slow Folder", slow);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let finished = Arc::new(AtomicBool::new(false));
    let finished_clone = Arc::clone(&finished);
    let db_clone = Arc::clone(&db);
    let pipeline_clone = Arc::clone(&pipeline);
    let fs_clone = Arc::clone(&fs);
    let progress = Arc::new(AtomicBool::new(false));
    let progress_clone = Arc::clone(&progress);
    let handle = tokio::spawn(async move {
        let result = pipeline_clone
            .run(source, fs_clone, "", CancellationToken::new(), move |p| {
                if !p.listing_done {
                    progress_clone.store(true, Ordering::SeqCst);
                }
            })
            .await
            .unwrap();
        finished_clone.store(true, Ordering::SeqCst);
        result
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut matched_early = false;
    while Instant::now() < deadline {
        let page = db_clone.get_library_page(&LibraryQuery::default()).unwrap();
        if page.total >= 1 {
            matched_early = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(matched_early, "movie should be in library before scan ends");
    assert!(
        !finished.load(Ordering::SeqCst),
        "scan should still be running when movie appears"
    );
    let report = handle.await.unwrap();
    assert_eq!(report.movies_matched, 1);
    assert_eq!(report.scan.outcome, velox_scan::ScanOutcome::Completed);
}

#[tokio::test]
async fn coordinator_coalesces_duplicate_requests_and_limits_two_sources() {
    let fs = Arc::new(FakeFs::new());
    let mut root = FakeFolder::new(vec![
        velox_test_support::fdir("", "Folder A"),
        velox_test_support::fdir("", "Folder B"),
    ]);
    // Long enough that a busy machine cannot blur "together" and "one by one".
    root.list_delay = Duration::from_secs(1);
    fs.set_folder_config("", root);
    fs.set_folder("Folder A", vec![]);
    fs.set_folder("Folder B", vec![]);
    let db = memory_db();
    let source1 = create_source(&db);
    let source2 = db
        .create_source(&velox_model::library::SourceInput {
            kind: velox_model::library::SourceKind::Local,
            name: "second".into(),
            address: "/fictional/second".into(),
            options: String::new(),
            credential_ref: None,
        })
        .unwrap()
        .id;
    let source3 = db
        .create_source(&velox_model::library::SourceInput {
            kind: velox_model::library::SourceKind::Local,
            name: "third".into(),
            address: "/fictional/third".into(),
            options: String::new(),
            credential_ref: None,
        })
        .unwrap()
        .id;
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let (r1, r2) = tokio::join!(
        pipeline.run(source1, fs.clone(), "", CancellationToken::new(), |_| {}),
        pipeline.run(source1, fs.clone(), "", CancellationToken::new(), |_| {}),
    );
    assert_eq!(r1.unwrap().scan.files_scanned, 0);
    assert_eq!(r2.unwrap().scan.files_scanned, 0);
    let root_lists_for_duplicate = fs.list_log().iter().filter(|path| path.is_empty()).count();
    assert_eq!(root_lists_for_duplicate, 1);

    fs.clear_logs();
    let start = Instant::now();
    let old_starts = fs.list_starts().len();
    let a = pipeline.run(source1, fs.clone(), "", CancellationToken::new(), |_| {});
    let b = pipeline.run(source2, fs.clone(), "", CancellationToken::new(), |_| {});
    let c = pipeline.run(source3, fs.clone(), "", CancellationToken::new(), |_| {});
    let (ra, rb, rc) = tokio::join!(a, b, c);
    ra.unwrap();
    rb.unwrap();
    rc.unwrap();
    let elapsed = start.elapsed();
    let starts: Vec<_> = fs
        .list_starts()
        .into_iter()
        .skip(old_starts)
        .filter(|(path, _)| path.is_empty())
        .map(|(_, time)| time)
        .collect();
    assert_eq!(starts.len(), 3);
    let first = starts.iter().min().unwrap();
    let mut sorted = starts.clone();
    sorted.sort();
    assert!(sorted[1].duration_since(*first) < Duration::from_millis(800));
    assert!(sorted[2].duration_since(*first) >= Duration::from_millis(900));
    assert!(elapsed >= Duration::from_millis(1800));
}

#[tokio::test(flavor = "multi_thread")]
async fn random_cancellation_resumes_to_same_result_two_hundred_times() {
    let server = Arc::new(start_tmdb(fixture_catalog()).await);
    let baseline_db = memory_db();
    let baseline_source = create_source(&baseline_db);
    let baseline_pipeline = LibraryPipeline::new(Arc::clone(&baseline_db), pipeline_options());
    baseline_pipeline.set_tmdb(Some(tmdb_client(&server)));
    let baseline_fs = fixture_fs();
    let baseline_started = Instant::now();
    run_pipeline(
        &baseline_db,
        &baseline_pipeline,
        &baseline_fs,
        baseline_source,
    )
    .await;
    let baseline_elapsed = baseline_started.elapsed();
    let baseline = Arc::new(state_summary(&baseline_db, baseline_source));
    let span_us = (baseline_elapsed.as_micros() as u64).max(20_000);

    let mut cases = Vec::with_capacity(200);
    let mut seed: u64 = 0x9e3779b97f4a7c15;
    for iteration in 0..200 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let delay_us = seed % span_us;
        cases.push((iteration, seed, delay_us));
    }

    let concurrency = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 6);
    let mut iter = cases.into_iter();
    let mut set = tokio::task::JoinSet::new();

    let spawn_one = |set: &mut tokio::task::JoinSet<()>,
                     iteration: usize,
                     seed: u64,
                     delay_us: u64,
                     server: Arc<velox_test_support::TestServer>,
                     baseline: Arc<String>| {
        set.spawn(async move {
            let db = memory_db();
            let source = create_source(&db);
            let fs = fixture_fs();
            let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
            pipeline.set_tmdb(Some(tmdb_client(&server)));
            let cancel = CancellationToken::new();
            let cancel_job = cancel.clone();
            let pipeline_job = Arc::clone(&pipeline);
            let fs_job = Arc::clone(&fs);
            let job = tokio::spawn(async move {
                let _ = pipeline_job
                    .run(source, fs_job, "", cancel_job, |_| {})
                    .await;
            });
            tokio::time::sleep(Duration::from_micros(delay_us)).await;
            let cancelled_at = Instant::now();
            cancel.cancel();
            job.await.unwrap();
            let cancel_return = cancelled_at.elapsed();
            assert!(
                cancel_return < Duration::from_secs(10),
                "cancel took {cancel_return:?} at iteration {iteration}, seed {seed}"
            );
            let report = pipeline
                .run(
                    source,
                    fs.clone(),
                    "",
                    CancellationToken::new(),
                    |_| {},
                )
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "resume failed at iteration {iteration}, seed {seed}, delay {delay_us}: {error}"
                    )
                });
            assert_eq!(report.scan.outcome, velox_scan::ScanOutcome::Completed);
            let summary = state_summary(&db, source);
            assert_eq!(
                summary, *baseline,
                "mismatch at iteration {iteration}, seed {seed}, delay {delay_us}"
            );
        });
    };

    for _ in 0..concurrency {
        if let Some((iteration, seed, delay_us)) = iter.next() {
            spawn_one(
                &mut set,
                iteration,
                seed,
                delay_us,
                Arc::clone(&server),
                Arc::clone(&baseline),
            );
        }
    }
    while let Some(res) = set.join_next().await {
        res.unwrap();
        if let Some((iteration, seed, delay_us)) = iter.next() {
            spawn_one(
                &mut set,
                iteration,
                seed,
                delay_us,
                Arc::clone(&server),
                Arc::clone(&baseline),
            );
        }
    }
}
