mod common;

use common::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use velox_library::LibraryPipeline;
use velox_scan::ScanOptions;
use velox_test_support::{fdir, ffile, FakeFs};

fn temp_db_path(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "velox_perf_rescan_{}_{}_{}",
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "release-only: flat 300 shows / 5000 files + 100k archive rescan"]
async fn flat_library_one_new_file_rescan_under_one_second() {
    let path = temp_db_path("flat");
    let db = Arc::new(velox_storage::VeloxDatabase::open(&path).unwrap());
    let source = create_source(&db);
    {
        let mut conn = rusqlite::Connection::open(&path).unwrap();
        let tx = conn.transaction().unwrap();
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO files (
                        source_id, locator, folder, size_bytes, modified_at_epoch_sec, etag,
                        first_seen_at_epoch_sec, seen_in_scan, probed, match_state, in_library
                     ) VALUES (?1, ?2, ?3, 100, 100, ?4, 100, 1, 0, ?5, 1)",
                )
                .unwrap();
            let mut count = 0u64;
            for show in 0..300u64 {
                let episodes = if show < 200 { 17 } else { 16 };
                for episode in 1..=episodes {
                    let name = format!("Show{show:03} S01E{episode:02}.mkv");
                    stmt.execute(rusqlite::params![
                        source as i64,
                        name,
                        "",
                        format!("e-{count}"),
                        "auto",
                    ])
                    .unwrap();
                    count += 1;
                }
            }
            assert_eq!(count, 5000);
            for index in 0..100_000u64 {
                let name = format!("Archive/Group/Season/Film {index:06} (2020).mkv");
                stmt.execute(rusqlite::params![
                    source as i64,
                    name,
                    "Archive/Group/Season",
                    format!("a-{index}"),
                    "auto",
                ])
                .unwrap();
            }
            stmt.execute(rusqlite::params![
                source as i64,
                "Show000 S01E99.mkv",
                "",
                "new-file",
                "pending",
            ])
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let fs = Arc::new(FakeFs::new());
    let started = Instant::now();
    let report = pipeline
        .match_pending(source, fs, CancellationToken::new(), |_| {})
        .await
        .unwrap();
    let elapsed = started.elapsed();
    eprintln!(
        "PERF flat-new-file match_pending wall={:.3}s review_files={}",
        elapsed.as_secs_f64(),
        report.files_in_review
    );
    assert_eq!(report.files_in_review, 1);
    assert!(
        elapsed.as_secs_f64() <= 1.0,
        "rescan took {:.3}s",
        elapsed.as_secs_f64()
    );
    cleanup_db(&path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "release-only: append one episode to a 1200-episode show with NFOs"]
async fn append_to_1200_episode_show_under_two_seconds_and_few_nfo_reads() {
    let catalog =
        Catalog::default().show(FixtureShow::new(20_900, "Long Serial", 2020).season(1, 1300));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Long Serial"]);
    fs.set_folder("Long Serial", vec![fdir("Long Serial", "Season 1")]);
    let mut videos: Vec<(String, u64)> = Vec::new();
    let mut extras: Vec<(String, String)> = Vec::new();
    for episode in 1..=1200u64 {
        videos.push((format!("Long Serial S01E{episode:04}.mkv"), 100 + episode));
        extras.push((
            format!("Long Serial S01E{episode:04}.nfo"),
            format!(
                "<episodedetails><season>1</season><episode>{episode}</episode><title>Episode {episode}</title></episodedetails>"
            ),
        ));
    }
    let video_refs: Vec<(&str, u64)> = videos.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let extra_refs: Vec<(&str, &str)> = extras
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    folder_with(&fs, "Long Serial/Season 1", &video_refs, &extra_refs);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let first = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(first.episodes_linked, 1200);
    videos.push(("Long Serial S01E1201.mkv".to_string(), 1301));
    extras.push((
        "Long Serial S01E1201.nfo".to_string(),
        "<episodedetails><season>1</season><episode>1201</episode><title>Episode 1201</title></episodedetails>"
            .to_string(),
    ));
    let video_refs: Vec<(&str, u64)> = videos.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let extra_refs: Vec<(&str, &str)> = extras
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    folder_with(&fs, "Long Serial/Season 1", &video_refs, &extra_refs);
    fs.set_read_delay(Duration::from_millis(20));
    fs.reset_io_counters();
    let started = Instant::now();
    let second = run_pipeline(&db, &pipeline, &fs, source).await;
    let elapsed = started.elapsed();
    eprintln!(
        "PERF long-show append wall={:.3}s nfo_reads={} linked={}",
        elapsed.as_secs_f64(),
        fs.read_calls(),
        second.episodes_linked
    );
    assert!(second.episodes_linked >= 1);
    assert!(fs.read_calls() <= 10, "read {} NFO files", fs.read_calls());
    assert!(
        elapsed.as_secs_f64() <= 2.0,
        "append took {:.3}s",
        elapsed.as_secs_f64()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "release-only: 100k files inside one top-level folder"]
async fn top_folder_hundred_thousand_files_chunked() {
    let fs = FakeFs::new();
    let shows = std::env::var("PERF_TOP_SHOWS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(2000usize);
    let episodes = 50usize;
    let mut top_entries = Vec::new();
    for show in 0..shows {
        let show_name = format!("Show{show:04}");
        let season_folder = format!("Top/{show_name}/Season 1");
        top_entries.push(fdir("Top", &show_name));
        fs.set_folder(
            &format!("Top/{show_name}"),
            vec![fdir(&format!("Top/{show_name}"), "Season 1")],
        );
        let mut entries = Vec::new();
        for episode in 1..=episodes {
            entries.push(ffile(
                &season_folder,
                &format!("{show_name} S01E{episode:03}.mkv"),
                100,
                100,
            ));
        }
        fs.set_folder(&season_folder, entries);
    }
    fs.set_folder("Top", top_entries);
    fs.set_folder("", vec![fdir("", "Top")]);
    let db_path = temp_db_path("top100k");
    let db = Arc::new(velox_storage::VeloxDatabase::open(&db_path).unwrap());
    let source = create_source(&db);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let started = Instant::now();
    let report = match pipeline
        .run(source, Arc::new(fs), "", CancellationToken::new(), |_| {})
        .await
    {
        Ok(report) => report,
        Err(error) => panic!("pipeline run failed: {error}"),
    };
    eprintln!(
        "PERF top-folder-100k wall={:.3}s scan_files={} ignored={}",
        started.elapsed().as_secs_f64(),
        report.scan.files_scanned,
        report.files_ignored
    );
    assert_eq!(report.scan.files_scanned, (shows * episodes) as u64);
    cleanup_db(&db_path);
}

#[allow(dead_code)]
fn _scan_default_options() -> ScanOptions {
    ScanOptions {
        min_video_bytes: 1,
        ..Default::default()
    }
}
