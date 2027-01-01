use crate::common;

use common::*;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use velox_library::LibraryPipeline;
use velox_model::library::FileMatchState;
use velox_scan::{scan_source, ScanOptions};
use velox_storage::VeloxDatabase;
use velox_test_support::{fdir, ffile, FakeFolder, FakeFs};

#[tokio::test]
async fn show_group_accepts_valid_episode_and_reviews_unknown_episode() {
    // Three listed episodes: one file per season does not add up to them.
    let catalog =
        Catalog::default().show(FixtureShow::new(2100, "Quiet Signal", 2020).season(1, 3));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Quiet Signal"]);
    fs.set_folder(
        "Quiet Signal",
        vec![
            fdir("Quiet Signal", "Season 1"),
            fdir("Quiet Signal", "Season 2"),
        ],
    );
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![ffile(
            "Quiet Signal/Season 1",
            "Quiet Signal S01E01.mkv",
            100,
            100,
        )],
    );
    fs.set_folder(
        "Quiet Signal/Season 2",
        vec![ffile(
            "Quiet Signal/Season 2",
            "Quiet Signal S02E01.mkv",
            100,
            100,
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.episodes_linked, 1);
    let valid = file_by_locator(&db, source, "Quiet Signal/Season 1/Quiet Signal S01E01.mkv");
    let invalid = file_by_locator(&db, source, "Quiet Signal/Season 2/Quiet Signal S02E01.mkv");
    assert_eq!(valid.match_state, FileMatchState::Auto);
    assert_eq!(invalid.match_state, FileMatchState::Pending);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(
        group.reason,
        velox_model::library::ReviewReason::EpisodeUnknown
    );
    assert_eq!(group.known_show_tmdb_id, Some(2100));
    assert_eq!(group.file_ids, vec![invalid.id]);
}

#[tokio::test]
async fn ambiguous_show_candidates_include_season_counts() {
    let catalog = Catalog::default()
        .show(
            FixtureShow::new(2111, "Twin Show", 2020)
                .season(1, 2)
                .season(2, 3),
        )
        .show(FixtureShow::new(2112, "Twin Show", 2020).season(1, 4));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Twin Show"]);
    fs.set_folder(
        "Twin Show",
        vec![velox_test_support::ffile(
            "Twin Show",
            "Twin Show S01E01.mkv",
            100,
            100,
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.files_in_review, 1);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.candidates.len(), 2);
    for candidate in &group.candidates {
        assert!(
            !candidate.seasons.is_empty(),
            "show candidate should include season counts: {candidate:?}"
        );
    }
}

#[tokio::test]
async fn ambiguous_retry_waits_seven_days_then_repeats() {
    let catalog = Catalog::default()
        .show(FixtureShow::new(2121, "Daily Bulletin", 2020).season(1, 2))
        .show(FixtureShow::new(2122, "Daily Bulletin", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db_path = std::env::temp_dir().join(format!(
        "velox_library_ambiguous_{}_{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&db_path);
    let db = Arc::new(VeloxDatabase::open(&db_path).unwrap());
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Daily Bulletin"]);
    fs.set_folder(
        "Daily Bulletin",
        vec![velox_test_support::ffile(
            "Daily Bulletin",
            "Daily Bulletin S01E01.mkv",
            100,
            100,
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, velox_model::library::ReviewReason::Ambiguous);
    let before = server.requests.lock().unwrap().len();
    let revision = db.get_library_page(&Default::default()).unwrap().revision;
    let second = pipeline
        .match_pending(source, fs.clone(), CancellationToken::new(), |_| {})
        .await
        .unwrap();
    assert_eq!(second.tmdb_requests, 0);
    assert_eq!(server.requests.lock().unwrap().len(), before);
    assert_eq!(
        db.get_library_page(&Default::default()).unwrap().revision,
        revision
    );
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "UPDATE review_groups SET last_attempt_at_epoch_sec = last_attempt_at_epoch_sec - 8 * 86400",
            [],
        )
        .unwrap();
    }
    let third = pipeline
        .match_pending(source, fs.clone(), CancellationToken::new(), |_| {})
        .await
        .unwrap();
    assert!(third.tmdb_requests > 0 || server.requests.lock().unwrap().len() > before);
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
}

#[tokio::test]
async fn ignored_file_returns_to_pending_on_nfo_change_and_rename() {
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Extras", "Anchors"]);
    folder_with(&fs, "Extras", &[("Making Of.mkv", 1024 * 1024)], &[]);
    folder_with(&fs, "Anchors", &[("Anchor.mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    run_pipeline(&db, &pipeline, &fs, source).await;
    let ignored = file_by_locator(&db, source, "Extras/Making Of.mkv");
    assert_eq!(ignored.match_state, FileMatchState::Ignored);
    let options = ScanOptions {
        min_video_bytes: 1,
        retry_base_delay: std::time::Duration::ZERO,
        retry_max_delay: std::time::Duration::ZERO,
        ..Default::default()
    };
    // Adding an NFO attachment resets ignored to pending.
    fs.set_folder(
        "Extras",
        vec![
            ffile("Extras", "Making Of.mkv", 1024 * 1024, 100),
            velox_test_support::ffile_etag("Extras", "extra.nfo", 20, 100, Some("nfo-v1")),
        ],
    );
    fs.set_file_bytes(
        "Extras/extra.nfo",
        nfo_bytes("<movie><title>X</title></movie>"),
    );
    scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        options.clone(),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(
        file_by_locator(&db, source, "Extras/Making Of.mkv").match_state,
        FileMatchState::Pending
    );
    // Pipeline marks it ignored again, then a rename resets it to pending.
    run_pipeline(&db, &pipeline, &fs, source).await;
    let re_ignored = file_by_locator(&db, source, "Extras/Making Of.mkv");
    assert_eq!(re_ignored.match_state, FileMatchState::Ignored);
    let old_id = re_ignored.id;
    fs.set_folder("Extras", vec![]);
    fs.set_folder(
        "Anchors",
        vec![
            ffile("Anchors", "Anchor.mkv", 100, 100),
            ffile("Anchors", "Harbor Film (2020).mkv", 1024 * 1024, 100),
        ],
    );
    scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        options,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap();
    let moved = file_by_locator(&db, source, "Anchors/Harbor Film (2020).mkv");
    assert_eq!(moved.id, old_id);
    assert_eq!(moved.match_state, FileMatchState::Pending);

    let catalog = Catalog::default().movie(FixtureMovie::new(2201, "Harbor Film", 2020));
    let server = start_tmdb(catalog).await;
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(
        file_by_locator(&db, source, "Anchors/Harbor Film (2020).mkv").match_state,
        FileMatchState::Auto
    );
}

#[tokio::test]
async fn adding_nfo_links_pending_review_file_and_removes_group() {
    let catalog = Catalog::default().movie(FixtureMovie::new(2211, "Harbor Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Unknown Blob"]);
    folder_with(&fs, "Unknown Blob", &[("Unknown Blob.mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(groups(&db, source).len(), 1);
    folder_with(
        &fs,
        "Unknown Blob",
        &[("Unknown Blob.mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Harbor Film</title><tmdbid>2211</tmdbid><year>2020</year></movie>",
        )],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(groups(&db, source).is_empty());
    let file = file_by_locator(&db, source, "Unknown Blob/Unknown Blob.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    assert!(link.movie_id.is_some());
}

#[tokio::test]
async fn removing_source_during_first_scan_stops_quietly() {
    let catalog = Catalog::default().movie(FixtureMovie::new(2221, "Harbor Film", 2020));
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
    slow.list_delay = std::time::Duration::from_millis(250);
    fs.set_folder_config("Slow Folder", slow);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let db_remove = Arc::clone(&db);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        let _ = db_remove.remove_source(source);
    });
    let report = pipeline
        .run(source, fs.clone(), "", CancellationToken::new(), |_| {})
        .await
        .expect("source removal should stop quietly");
    assert_eq!(report.scan.outcome, velox_scan::ScanOutcome::Cancelled);
}
