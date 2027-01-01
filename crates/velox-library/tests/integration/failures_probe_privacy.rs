use crate::common;

use common::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use velox_library::{LibraryPipeline, TmdbStatus};
use velox_metadata::{TmdbClient, TmdbConfig};
use velox_model::library::{FileMatchState, NewReviewGroup, ReviewReason, ReviewTarget};
use velox_storage::VeloxDatabase;
use velox_test_support::{start_server, FakeFs, Request, Response};

fn offline_client() -> TmdbClient {
    TmdbClient::new(TmdbConfig {
        api_base: "http://127.0.0.1:1/3".into(),
        image_base: "http://127.0.0.1:1/img".into(),
        credential: "test-key".into(),
        language: "en-US".into(),
        fallback_languages: Vec::new(),
        region: None,
    })
    .unwrap()
    .with_retry_base(Duration::from_millis(1))
}

#[tokio::test]
async fn no_key_reports_not_configured_then_key_added_matches() {
    let catalog = Catalog::default().movie(FixtureMovie::new(701, "Harbor Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Harbor Film (2020)"]);
    folder_with(
        &fs,
        "Harbor Film (2020)",
        &[("Harbor Film (2020).mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::NotConfigured);
    assert_eq!(report.tmdb_requests, 0);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::NotConfigured);
    assert_eq!(
        all_files(&db, source)[0].match_state,
        FileMatchState::Pending
    );
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::Ok);
    assert!(report.movies_matched >= 1);
    assert!(groups(&db, source).is_empty());
    assert_eq!(all_files(&db, source)[0].match_state, FileMatchState::Auto);
}

#[tokio::test]
async fn rejected_key_stops_run_and_records_key_rejected() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(711, "Film One", 2020))
        .movie(FixtureMovie::new(712, "Film Two", 2020));
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_handler = Arc::clone(&calls);
    let server = start_server(move |_request: Request| {
        calls_handler.fetch_add(1, Ordering::SeqCst);
        Response::json(401, json!({"status_message": "bad key"}))
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Film One (2020)", "Film Two (2020)"]);
    folder_with(&fs, "Film One (2020)", &[("Film One (2020).mkv", 100)], &[]);
    folder_with(&fs, "Film Two (2020)", &[("Film Two (2020).mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::KeyRejected);
    let groups = groups(&db, source);
    assert_eq!(groups.len(), 2);
    assert!(groups
        .iter()
        .all(|group| group.reason == ReviewReason::KeyRejected));
    assert_eq!(
        all_files(&db, source)
            .iter()
            .filter(|file| file.match_state == FileMatchState::Pending)
            .count(),
        2
    );
    assert!(calls.load(Ordering::SeqCst) <= 4);
    let first_calls = calls.load(Ordering::SeqCst);
    let _ = catalog;
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(calls.load(Ordering::SeqCst) >= first_calls);
}

#[tokio::test]
async fn initially_offline_keeps_pending_and_nfo_direct_enters_library() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(721, "Online Film", 2020))
        .movie(FixtureMovie::new(722, "Offline Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Online Film (2020)", "Offline Film (2020)"]);
    folder_with(
        &fs,
        "Online Film (2020)",
        &[("Online Film (2020).mkv", 100)],
        &[],
    );
    folder_with(
        &fs,
        "Offline Film (2020)",
        &[("Offline Film (2020).mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Offline Film</title><tmdbid>722</tmdbid><year>2020</year></movie>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(offline_client()));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::Offline);
    assert!(report.tmdb_requests > 0);
    assert_eq!(report.movies_matched, 1);
    let online = file_by_locator(&db, source, "Online Film (2020)/Online Film (2020).mkv");
    let offline = file_by_locator(&db, source, "Offline Film (2020)/Offline Film (2020).mkv");
    assert_eq!(online.match_state, FileMatchState::Pending);
    assert_eq!(offline.match_state, FileMatchState::Auto);
    let movie_id = db.list_file_links(&[offline.id]).unwrap()[0]
        .movie_id
        .unwrap();
    assert!(db.get_movie(movie_id).unwrap().unwrap().needs_completion);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::Offline);
    assert_eq!(group.file_ids, vec![online.id]);

    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::Ok);
    assert!(groups(&db, source).is_empty());
    assert_eq!(
        file_by_locator(&db, source, "Online Film (2020)/Online Film (2020).mkv").match_state,
        FileMatchState::Auto
    );
    let movie = db.get_movie(movie_id).unwrap().unwrap();
    assert!(!movie.needs_completion);
}

#[tokio::test]
async fn disconnect_mid_run_marks_offline_and_next_run_resumes() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(731, "Film One", 2020))
        .movie(FixtureMovie::new(732, "Film Two", 2020));
    let base_handler = catalog_handler(catalog.clone());
    let server = start_server(move |request: Request| {
        let mut response = base_handler(request);
        response = response.delay(Duration::from_millis(120));
        response
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Film One (2020)", "Film Two (2020)"]);
    folder_with(&fs, "Film One (2020)", &[("Film One (2020).mkv", 100)], &[]);
    folder_with(&fs, "Film Two (2020)", &[("Film Two (2020).mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let run_pipeline_clone = Arc::clone(&pipeline);
    let db_clone = Arc::clone(&db);
    let fs_clone = Arc::clone(&fs);
    let run = tokio::spawn(async move {
        run_pipeline(&db_clone, &run_pipeline_clone, &fs_clone, source).await
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while server.requests.lock().unwrap().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!server.requests.lock().unwrap().is_empty());
    server.stop().await;
    let report = run.await.unwrap();
    assert_eq!(report.tmdb_status, TmdbStatus::Offline);
    assert!(groups(&db, source)
        .iter()
        .all(|group| group.reason == ReviewReason::Offline));

    let catalog = Catalog::default()
        .movie(FixtureMovie::new(731, "Film One", 2020))
        .movie(FixtureMovie::new(732, "Film Two", 2020));
    let server = start_tmdb(catalog).await;
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::Ok);
    assert_eq!(report.movies_matched, 2);
    assert!(groups(&db, source).is_empty());
}

#[tokio::test]
async fn persistent_rate_limit_stops_offline() {
    let server = start_server(|_request: Request| {
        Response::json(429, json!({"status_message": "slow down"}))
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Film One (2020)"]);
    folder_with(&fs, "Film One (2020)", &[("Film One (2020).mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::Offline);
    assert!(report.tmdb_requests > 1);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::Offline);
    assert_eq!(
        all_files(&db, source)[0].match_state,
        FileMatchState::Pending
    );
}

#[tokio::test]
async fn single_group_server_error_is_skipped_but_other_group_matches() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(741, "Broken Film", 2020))
        .movie(FixtureMovie::new(742, "Good Film", 2020));
    let server = start_server(move |request: Request| {
        if request
            .query_pairs()
            .get("query")
            .is_some_and(|query| query.contains("Broken"))
        {
            return Response::json(500, json!({"status_message": "boom"}));
        }
        catalog_response(&catalog, &request)
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Broken Film (2020)", "Good Film (2020)"]);
    folder_with(
        &fs,
        "Broken Film (2020)",
        &[("Broken Film (2020).mkv", 100)],
        &[],
    );
    folder_with(
        &fs,
        "Good Film (2020)",
        &[("Good Film (2020).mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::Ok);
    assert_eq!(report.movies_matched, 1);
    assert_eq!(
        file_by_locator(&db, source, "Broken Film (2020)/Broken Film (2020).mkv").match_state,
        FileMatchState::Pending
    );
    assert_eq!(
        file_by_locator(&db, source, "Good Film (2020)/Good Film (2020).mkv").match_state,
        FileMatchState::Auto
    );
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::Offline);
}

#[tokio::test]
async fn five_consecutive_server_errors_stop_stage() {
    let server = start_server(|_request: Request| {
        Response::json(503, json!({"status_message": "server down"}))
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    let folders: Vec<String> = (0..10).map(|index| format!("Film{index} (2020)")).collect();
    let refs: Vec<&str> = folders.iter().map(String::as_str).collect();
    root_folders(&fs, &refs);
    for (index, folder) in folders.iter().enumerate() {
        folder_with(
            &fs,
            folder,
            &[(&format!("Film{index} (2020).mkv"), 100)],
            &[],
        );
    }
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::Offline);
    let groups = groups(&db, source);
    assert_eq!(groups.len(), 10);
    assert!(groups.iter().all(|g| g.reason == ReviewReason::Offline));
    let requests = server.requests.lock().unwrap().len();
    assert!(
        requests < 10 * 4,
        "should stop before every group retries: {requests}"
    );
}

#[tokio::test]
async fn privacy_requests_contain_only_clean_titles_years_and_ids() {
    let catalog = Catalog::default().movie(FixtureMovie::new(751, "Clean Title", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["PrivateFolder"]);
    folder_with(
        &fs,
        "PrivateFolder",
        &[("Clean Title (2020) 1080p SecretGroup.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let requests = server.requests.lock().unwrap();
    assert!(!requests.is_empty());
    for request in requests.iter() {
        for (key, value) in request.query_pairs() {
            if key == "api_key" {
                continue;
            }
            for forbidden in [".mkv", "SecretGroup", "/fictional/library", "1080p"] {
                assert!(
                    !value.contains(forbidden),
                    "request leaked {forbidden}: {key}={value}"
                );
            }
            assert!(!value.contains('/'));
        }
    }
}

fn patch_file(fs: &FakeFs, locator: &str) {
    fs.set_file_bytes(locator, velox_test_support::sample_video_60s_bytes());
}

#[tokio::test]
async fn runtime_probe_sums_parts_and_parts_are_stored_for_linked_movies() {
    let mut good_runtime = FixtureMovie::new(761, "Long Film", 2020);
    good_runtime.year = None;
    good_runtime.runtime_minutes = Some(2);
    let mut bad_runtime = FixtureMovie::new(762, "Long Film", 2020);
    bad_runtime.year = None;
    bad_runtime.runtime_minutes = Some(150);
    let catalog = Catalog::default().movie(good_runtime).movie(bad_runtime);
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Long Film"]);
    folder_with(
        &fs,
        "Long Film",
        &[("Long Film CD1.mkv", 100), ("Long Film CD2.mkv", 100)],
        &[],
    );
    patch_file(&fs, "Long Film/Long Film CD1.mkv");
    patch_file(&fs, "Long Film/Long Film CD2.mkv");
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let files = all_files(&db, source);
    assert_eq!(files.len(), 2);
    assert!(files
        .iter()
        .all(|file| file.metadata.duration_ms == Some(60_000)));
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::Ambiguous);
    assert_eq!(group.candidates[0].tmdb_id, 761);
    let requests = server.requests.lock().unwrap().clone();
    assert!(requests.iter().any(|r| r.path() == "/3/search/movie"));

    // Parts on a linked movie are stored and ordered together.
    let catalog = Catalog::default().movie(FixtureMovie::new(765, "Part Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Part Film (2020)"]);
    folder_with(
        &fs,
        "Part Film (2020)",
        &[
            ("Part Film (2020) CD1.mkv", 100),
            ("Part Film (2020) CD2.mkv", 100),
        ],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.movies_matched, 1);
    let files = all_files(&db, source);
    let movie_id = db.list_file_links(&[files[0].id]).unwrap()[0]
        .movie_id
        .unwrap();
    let detail = db.get_movie_detail(movie_id).unwrap().unwrap();
    let parts: Vec<Option<u32>> = detail.versions.iter().map(|v| v.part).collect();
    assert_eq!(parts, vec![Some(1), Some(2)]);
}

#[tokio::test]
async fn probe_panic_only_affects_that_file_and_group_survives() {
    let mut first = FixtureMovie::new(771, "Crash Film", 2020);
    first.year = None;
    let catalog =
        Catalog::default()
            .movie(first)
            .movie(FixtureMovie::new(772, "Healthy Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Crash Film", "Healthy Film (2020)"]);
    folder_with(&fs, "Crash Film", &[("Crash Film.mkv", 100)], &[]);
    folder_with(
        &fs,
        "Healthy Film (2020)",
        &[("Healthy Film (2020).mkv", 100)],
        &[],
    );
    fs.set_panic_open("Crash Film/Crash Film.mkv");
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.movies_matched, 1);
    let crashed = file_by_locator(&db, source, "Crash Film/Crash Film.mkv");
    assert_eq!(crashed.match_state, FileMatchState::Pending);
    assert_eq!(crashed.metadata.duration_ms, None);
    let healthy = file_by_locator(&db, source, "Healthy Film (2020)/Healthy Film (2020).mkv");
    assert_eq!(healthy.match_state, FileMatchState::Auto);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::Ambiguous);
    assert!(!group.candidates.is_empty());
}

#[tokio::test]
async fn review_mute_survives_rebuild_with_new_episode_and_filters_queries() {
    let catalog = Catalog::default().show(FixtureShow::new(781, "Other Show", 2020).season(1, 1));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Mystery Show"]);
    fs.set_folder(
        "Mystery Show",
        vec![velox_test_support::fdir("Mystery Show", "Season 1")],
    );
    fs.set_folder(
        "Mystery Show/Season 1",
        vec![velox_test_support::ffile(
            "Mystery Show/Season 1",
            "Mystery Show S01E01.mkv",
            100,
            100,
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::NotFound);
    assert_eq!(db.count_review_groups(Some(source), false).unwrap(), 1);
    assert!(db.set_review_muted(group.id, true).unwrap());
    assert_eq!(db.count_review_groups(Some(source), false).unwrap(), 0);
    assert_eq!(db.count_review_groups(Some(source), true).unwrap(), 1);
    assert!(db
        .list_review_groups(Some(source), false)
        .unwrap()
        .is_empty());

    fs.set_folder(
        "Mystery Show/Season 1",
        vec![
            velox_test_support::ffile("Mystery Show/Season 1", "Mystery Show S01E01.mkv", 100, 100),
            velox_test_support::ffile("Mystery Show/Season 1", "Mystery Show S01E02.mkv", 100, 100),
        ],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let groups = groups(&db, source);
    assert_eq!(groups.len(), 1);
    assert!(groups[0].muted);
    assert_eq!(groups[0].file_ids.len(), 2);
}

#[tokio::test]
async fn merged_muted_and_normal_group_stays_unmuted_and_retry_after_seven_days() {
    let catalog = Catalog::default().movie(FixtureMovie::new(791, "Harbor Film", 2020));
    let server = start_tmdb(catalog).await;
    let db_path = std::env::temp_dir().join(format!(
        "velox_library_retry_{}_{}.sqlite",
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
    root_folders(&fs, &["Unknown Blob"]);
    folder_with(&fs, "Unknown Blob", &[("Unknown Blob.mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::NotFound);
    let request_count = server.requests.lock().unwrap().len();
    let revision = db.get_library_page(&Default::default()).unwrap().revision;
    let second = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(second.tmdb_requests, 0);
    assert_eq!(server.requests.lock().unwrap().len(), request_count);
    assert_eq!(
        db.get_library_page(&Default::default()).unwrap().revision,
        revision
    );
    assert_eq!(groups(&db, source).len(), 1);

    // Manipulate the attempt time beyond seven days.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "UPDATE review_groups SET last_attempt_at_epoch_sec = last_attempt_at_epoch_sec - 8 * 86400",
            [],
        )
        .unwrap();
    }
    let third = match_pending_pipeline(&db, &pipeline, &fs, source).await;
    assert!(third.tmdb_requests > 0);
    assert!(server.requests.lock().unwrap().len() > request_count);
    assert_eq!(groups(&db, source).len(), 1);

    // A merged group containing one muted file and one normal file is unmuted.
    let files = all_files(&db, source);
    let _ = files;
    let extra = db
        .register_file(source, "Unknown Blob/Unknown Two.mkv")
        .unwrap();
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute(
        "UPDATE files SET source_id = ?1, folder = 'Unknown Blob', in_library = 1 WHERE id = ?2",
        rusqlite::params![source as i64, extra as i64],
    )
    .unwrap();
    let first_id = groups(&db, source)[0].file_ids[0];
    let normal = NewReviewGroup {
        source_id: source,
        folder: "Unknown Blob".into(),
        target: ReviewTarget::Movie,
        title: "Unknown Blob".into(),
        year: None,
        reason: ReviewReason::NotFound,
        known_show_tmdb_id: None,
        query_key: "extra".into(),
        last_attempt_at_epoch_sec: 1,
        file_ids: vec![extra],
        candidates: Vec::new(),
    };
    db.replace_review_groups_subset(source, &[extra], &[normal])
        .unwrap();
    let group_id = groups(&db, source)
        .into_iter()
        .find(|group| group.file_ids.contains(&first_id))
        .unwrap()
        .id;
    db.set_review_muted(group_id, true).unwrap();
    let merged = NewReviewGroup {
        source_id: source,
        folder: "Unknown Blob".into(),
        target: ReviewTarget::Movie,
        title: "Unknown Blob".into(),
        year: None,
        reason: ReviewReason::NotFound,
        known_show_tmdb_id: None,
        query_key: "merged".into(),
        last_attempt_at_epoch_sec: 1,
        file_ids: vec![first_id, extra],
        candidates: Vec::new(),
    };
    db.replace_review_groups_subset(source, &[first_id, extra], &[merged])
        .unwrap();
    let merged_groups = db.list_review_groups(Some(source), true).unwrap();
    assert_eq!(merged_groups.len(), 1);
    assert!(!merged_groups[0].muted);
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
}

async fn match_pending_pipeline(
    _db: &Arc<VeloxDatabase>,
    pipeline: &Arc<LibraryPipeline>,
    fs: &Arc<FakeFs>,
    source_id: u64,
) -> velox_library::RunReport {
    pipeline
        .match_pending(
            source_id,
            fs.clone(),
            tokio_util::sync::CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap()
}
