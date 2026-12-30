mod common;

use common::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use velox_library::{LibraryPipeline, LibraryProgress};
use velox_test_support::{fdir, ffile, FakeFs};

fn temp_db_path(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "velox_perf_{}_{}_{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("library.sqlite")
}

fn cleanup_db(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    if let Some(parent) = path.parent() {
        let _ = std::fs::remove_dir_all(parent);
    }
}

fn alpha_name(mut value: u64) -> String {
    let mut out = Vec::new();
    loop {
        out.push((b'A' + (value % 26) as u8) as char);
        if value < 26 {
            break;
        }
        value = value / 26 - 1;
    }
    out.reverse();
    out.into_iter().collect()
}

fn build_fixture(
    movie_count: u64,
    show_count: u64,
    seasons: u32,
    episodes_per_season: u32,
) -> (Catalog, Arc<FakeFs>) {
    let mut catalog = Catalog::default();
    let fs = Arc::new(FakeFs::new());
    let mut root_entries = Vec::new();
    for index in 0..movie_count {
        // From 3000 up, so that no title number reads as a year.
        let title = format!("Movie {}", 3000 + index);
        let folder = format!("{title} (2020)");
        root_entries.push(fdir("", &folder));
        fs.set_folder(
            &folder,
            vec![ffile(&folder, &format!("{title} (2020).mkv"), 100, 100)],
        );
        catalog = catalog.movie(FixtureMovie::new(10_000 + index, &title, 2020));
    }
    for index in 0..show_count {
        let title = format!("Show{}", alpha_name(index));
        root_entries.push(fdir("", &title));
        let mut show = FixtureShow::new(20_000 + index, &title, 2019);
        let mut root_files = Vec::new();
        for season in 1..=seasons {
            let season_folder = format!("Season {season}");
            root_files.push(fdir(&title, &season_folder));
            let folder = format!("{title}/{season_folder}");
            let mut files = Vec::new();
            for episode in 1..=episodes_per_season {
                files.push(ffile(
                    &folder,
                    &format!("{title} S{season:02}E{episode:02}.mkv"),
                    100,
                    100,
                ));
            }
            fs.set_folder(&folder, files);
            show = show.season(season, episodes_per_season);
        }
        fs.set_folder(&title, root_files);
        catalog = catalog.show(show);
    }
    fs.set_folder("", root_entries);
    (catalog, fs)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "release-only performance check: cargo test --release -p velox-library --test perf -- --ignored --nocapture"]
async fn ten_thousand_files_first_and_second_run() {
    let movie_count = 2000u64;
    let show_count = 200u64;
    let seasons = 2u32;
    let episodes_per_season = 20u32;

    let (catalog, fs) = build_fixture(movie_count, show_count, seasons, episodes_per_season);
    let server = start_tmdb(catalog).await;
    let db_path = temp_db_path("10k");
    let db = Arc::new(velox_storage::VeloxDatabase::open(&db_path).unwrap());
    let source = create_source(&db);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));

    let started = Instant::now();
    let first = run_pipeline(&db, &pipeline, &fs, source).await;
    let first_wall = started.elapsed();
    eprintln!(
        "PERF 10k first: wall={:.3}s pipeline={:.3}s movies={} shows={} episodes={} requests={}",
        first_wall.as_secs_f64(),
        first.elapsed.as_secs_f64(),
        first.movies_matched,
        first.shows_matched,
        first.episodes_linked,
        first.tmdb_requests
    );
    assert_eq!(first.movies_matched, movie_count);
    assert_eq!(first.shows_matched, show_count);
    assert_eq!(
        first.episodes_linked,
        show_count * seasons as u64 * episodes_per_season as u64
    );
    assert!(
        first_wall.as_secs_f64() < 30.0,
        "first run took {:.3}s",
        first_wall.as_secs_f64()
    );

    let started = Instant::now();
    let second = run_pipeline(&db, &pipeline, &fs, source).await;
    let second_wall = started.elapsed();
    eprintln!(
        "PERF 10k second: wall={:.3}s pipeline={:.3}s requests={}",
        second_wall.as_secs_f64(),
        second.elapsed.as_secs_f64(),
        second.tmdb_requests
    );
    assert_eq!(second.tmdb_requests, 0);
    assert!(
        second_wall.as_secs_f64() < 2.0,
        "second run took {:.3}s",
        second_wall.as_secs_f64()
    );
    cleanup_db(&db_path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "release-only 100k performance check"]
async fn hundred_thousand_files_scale_linearly() {
    let movie_count = 20_000u64;
    let show_count = 2000u64;
    let seasons = 2u32;
    let episodes_per_season = 20u32;

    let (catalog, fs) = build_fixture(movie_count, show_count, seasons, episodes_per_season);
    let server = start_tmdb(catalog).await;
    let db_path = temp_db_path("100k");
    let db = Arc::new(velox_storage::VeloxDatabase::open(&db_path).unwrap());
    let source = create_source(&db);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));

    let started = Instant::now();
    let first = run_pipeline(&db, &pipeline, &fs, source).await;
    let first_wall = started.elapsed();
    eprintln!(
        "PERF 100k first: wall={:.3}s pipeline={:.3}s movies={} shows={} episodes={} requests={}",
        first_wall.as_secs_f64(),
        first.elapsed.as_secs_f64(),
        first.movies_matched,
        first.shows_matched,
        first.episodes_linked,
        first.tmdb_requests
    );
    assert_eq!(first.movies_matched, movie_count);
    assert_eq!(first.shows_matched, show_count);
    assert_eq!(
        first.episodes_linked,
        show_count * seasons as u64 * episodes_per_season as u64
    );
    let started = Instant::now();
    let second = run_pipeline(&db, &pipeline, &fs, source).await;
    let second_wall = started.elapsed();
    eprintln!(
        "PERF 100k second: wall={:.3}s pipeline={:.3}s requests={}",
        second_wall.as_secs_f64(),
        second.elapsed.as_secs_f64(),
        second.tmdb_requests
    );
    assert_eq!(second.tmdb_requests, 0);
    assert!(second_wall.as_secs_f64() < 10.0);
    cleanup_db(&db_path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "release-only delayed TMDB / cancellation check"]
async fn two_thousand_movies_with_slow_tmdb_and_cancel_resume() {
    let movie_count = 2000u64;
    let (catalog, fs) = build_fixture(movie_count, 0, 0, 0);
    let base_handler = catalog_handler(catalog);
    let server = velox_test_support::start_server(move |request| {
        base_handler(request).delay(Duration::from_millis(100))
    })
    .await;
    let db_path = temp_db_path("slow2000");
    let db = Arc::new(velox_storage::VeloxDatabase::open(&db_path).unwrap());
    let source = create_source(&db);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));

    let recognized = Arc::new(AtomicU64::new(0));
    let recognized_cb = Arc::clone(&recognized);
    let first_seen = Arc::new(AtomicU64::new(0));
    let first_seen_cb = Arc::clone(&first_seen);
    let db_probe = Arc::clone(&db);
    let progress_task = tokio::spawn(async move {
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut max_diff = 0i64;
        let mut seen_any = false;
        while Instant::now() < deadline {
            let page = db_probe.get_library_page(&Default::default()).unwrap();
            let count = page.total as i64;
            if count > 0 {
                seen_any = true;
                if first_seen_cb.load(Ordering::Relaxed) == 0 {
                    first_seen_cb.store(1, Ordering::Relaxed);
                }
            }
            let rec = recognized_cb.load(Ordering::Relaxed) as i64;
            if seen_any || rec > 0 {
                max_diff = max_diff.max((count - rec).abs());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        max_diff
    });
    let cancel = CancellationToken::new();
    let cancel_job = cancel.clone();
    let pipeline_job = Arc::clone(&pipeline);
    let fs_job = Arc::clone(&fs);
    let db_watch = Arc::clone(&db);
    let started = Instant::now();
    let run = tokio::spawn(async move {
        pipeline_job
            .run(
                source,
                fs_job,
                "",
                cancel_job,
                move |progress: LibraryProgress| {
                    recognized.store(progress.recognized_items, Ordering::Relaxed);
                },
            )
            .await
            .unwrap()
    });
    let first_deadline = Instant::now() + Duration::from_secs(3);
    let mut first_at = None;
    while Instant::now() < first_deadline {
        if db_watch
            .get_library_page(&Default::default())
            .unwrap()
            .total
            >= 1
        {
            first_at = Some(started.elapsed());
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    eprintln!(
        "PERF slow2000 first_movie={:?}",
        first_at.map(|d| d.as_secs_f64())
    );
    assert!(first_at.is_some(), "first movie did not appear within 3s");
    // Wait until roughly half is matched, then cancel.
    let half_deadline = Instant::now() + Duration::from_secs(90);
    let mut matched_at_cancel = 0u64;
    while Instant::now() < half_deadline {
        let total = db_watch
            .get_library_page(&Default::default())
            .unwrap()
            .total;
        matched_at_cancel = total;
        if total >= movie_count / 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let requests_before_cancel = server.requests.lock().unwrap().len();
    cancel.cancel();
    let _ = run.await.unwrap();
    let matched_after_cancel = db.get_library_page(&Default::default()).unwrap().total;
    progress_task.abort();
    let second_started = Instant::now();
    let resume = run_pipeline(&db, &pipeline, &fs, source).await;
    let resume_wall = second_started.elapsed();
    let remaining = movie_count.saturating_sub(matched_after_cancel);
    eprintln!(
        "PERF slow2000 cancel: matched_before={} matched_after={} requests_before={} remaining={} resume_wall={:.3}s resume_requests={}",
        matched_at_cancel,
        matched_after_cancel,
        requests_before_cancel,
        remaining,
        resume_wall.as_secs_f64(),
        resume.tmdb_requests
    );
    assert_eq!(
        db.get_library_page(&Default::default()).unwrap().total,
        movie_count
    );
    assert!(
        resume.tmdb_requests <= (remaining + 8) * 2,
        "second half made too many requests: {} for {remaining} remaining",
        resume.tmdb_requests
    );
    let max_diff = progress_task.await.unwrap_or(0);
    eprintln!("PERF slow2000 max_progress_db_diff={max_diff}");
    assert!(max_diff <= 8, "progress lagged database by {max_diff}");
    assert!(resume_wall.as_secs_f64() < 90.0);
    cleanup_db(&db_path);
}
