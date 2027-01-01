use crate::common;

use common::*;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use velox_library::LibraryPipeline;
use velox_model::library::{FileMatchState, ReviewReason};
use velox_storage::VeloxDatabase;
use velox_test_support::{fdir, ffile, start_server, FakeFs, Request};

fn temp_db(tag: &str) -> (Arc<VeloxDatabase>, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!(
        "velox_nfo_edges_{}_{}_{}.sqlite",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&path);
    let db = Arc::new(VeloxDatabase::open(&path).unwrap());
    (db, path)
}

fn cleanup_db(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
}

fn show_season_folder(
    fs: &FakeFs,
    root: &str,
    season: &str,
    videos: &[(&str, u64)],
    extras: &[(&str, &str)],
) {
    fs.set_folder(root, vec![fdir(root, season)]);
    folder_with(fs, &format!("{root}/{season}"), videos, extras);
}

#[tokio::test]
async fn multi_episode_file_with_nfo_keeps_second_episode_and_own_metadata() {
    let catalog = Catalog::default().show(FixtureShow::new(5101, "Twin Signal", 2020).season(1, 4));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Twin Signal"]);
    show_season_folder(
        &fs,
        "Twin Signal",
        "Season 1",
        &[("Twin Signal S01E01-E02.mkv", 100)],
        &[(
            "Twin Signal S01E01-E02.nfo",
            "<episodedetails><season>1</season><episode>2</episode><title>Second Nfo</title><plot>Second plot</plot></episodedetails>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.episodes_linked, 1);
    let file = all_files(&db, source).remove(0);
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    let mut numbers: Vec<(u32, u32)> = link
        .episodes
        .iter()
        .map(|ep| (ep.season_number, ep.episode_number))
        .collect();
    numbers.sort();
    assert_eq!(numbers, vec![(1, 1), (1, 2)]);
}

#[tokio::test]
async fn multiple_nfo_documents_union_episodes_with_own_titles() {
    let catalog = Catalog::default().show(FixtureShow::new(5102, "Double Nfo", 2020).season(1, 4));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Double Nfo"]);
    show_season_folder(
        &fs,
        "Double Nfo",
        "Season 1",
        &[("Double Nfo S01E01.mkv", 100)],
        &[(
            "Double Nfo S01E01.nfo",
            "<episodedetails><season>1</season><episode>1</episode><title>First Own</title><plot>Plot one</plot></episodedetails>\n\
             <episodedetails><season>1</season><episode>2</episode><title>Second Own</title><plot>Plot two</plot></episodedetails>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.episodes_linked, 1);
    let file = all_files(&db, source).remove(0);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    let mut pairs: Vec<(u32, u32, String)> = link
        .episodes
        .iter()
        .map(|ep| {
            let episode = db.get_episode(ep.episode_id).unwrap().unwrap();
            (ep.season_number, ep.episode_number, episode.title)
        })
        .collect();
    pairs.sort();
    assert_eq!(
        pairs,
        vec![
            (1, 1, "First Own".to_string()),
            (1, 2, "Second Own".to_string())
        ]
    );
}

#[tokio::test]
async fn season_nfo_titles_follow_their_own_season_number() {
    let catalog = Catalog::default().show(
        FixtureShow::new(5103, "Season Show", 2020)
            .season(1, 2)
            .season(2, 2),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Season Show"]);
    fs.set_folder(
        "Season Show",
        vec![
            fdir("Season Show", "Season 1"),
            fdir("Season Show", "Season 2"),
        ],
    );
    folder_with(
        &fs,
        "Season Show/Season 1",
        &[("Season Show S01E01.mkv", 100)],
        &[(
            "season.nfo",
            "<season><seasonnumber>1</seasonnumber><title>First Year</title></season>",
        )],
    );
    folder_with(
        &fs,
        "Season Show/Season 2",
        &[("Season Show S02E01.mkv", 101)],
        &[(
            "season.nfo",
            "<season><seasonnumber>2</seasonnumber><title>Second Year</title></season>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file1 = file_by_locator(&db, source, "Season Show/Season 1/Season Show S01E01.mkv");
    let link1 = db.list_file_links(&[file1.id]).unwrap().remove(0);
    let show = db.get_show(link1.episodes[0].show_id).unwrap().unwrap();
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let titles: Vec<(u32, Option<String>)> = detail
        .seasons
        .iter()
        .map(|season| (season.season.season_number, season.season.title.clone()))
        .collect();
    assert!(
        titles.contains(&(1, Some("First Year".to_string()))),
        "{titles:?}"
    );
    assert!(
        titles.contains(&(2, Some("Second Year".to_string()))),
        "{titles:?}"
    );
}

#[tokio::test]
async fn same_title_show_with_too_few_episodes_cannot_win_by_popularity() {
    let mut small = FixtureShow::new(5104, "Twin Show", 2020).season(1, 12);
    small.popularity = 50.0;
    let mut large = FixtureShow::new(5105, "Twin Show", 2020).season(1, 60);
    large.popularity = 2.0;
    let catalog = Catalog::default().show(small).show(large);
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Twin Show"]);
    show_season_folder(
        &fs,
        "Twin Show",
        "Season 1",
        &[("Twin Show S01E45.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = all_files(&db, source).remove(0);
    if file.match_state == FileMatchState::Auto {
        let link = db.list_file_links(&[file.id]).unwrap().remove(0);
        assert_eq!(link.episodes[0].show_tmdb_id, Some(5105));
    } else {
        assert_eq!(file.match_state, FileMatchState::Pending);
    }
}

#[tokio::test]
async fn candidate_season_fetch_error_stays_offline_without_auto_pick() {
    let mut a = FixtureShow::new(5206, "Twin Show", 2020)
        .season(0, 50)
        .season(1, 2);
    let c = FixtureShow::new(5207, "Twin Show", 2020).season(1, 2);
    let d = FixtureShow::new(5208, "Twin Show", 2020).season(1, 2);
    let mut b = FixtureShow::new(5209, "Twin Show", 2020)
        .season(0, 50)
        .season(1, 2);
    a.popularity = 10.0;
    b.popularity = 10.0;
    let catalog = Catalog::default().show(a).show(c).show(d).show(b);
    let base = catalog_handler(catalog);
    let server = start_server(move |request: Request| {
        if request.path() == "/3/tv/5209" {
            let query = request.query_pairs();
            if query
                .get("append_to_response")
                .is_some_and(|value| value.contains("aggregate_credits"))
            {
                return velox_test_support::Response::json(
                    500,
                    serde_json::json!({"status_message": "boom"}),
                );
            }
        }
        base(request)
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Twin Show"]);
    show_season_folder(
        &fs,
        "Twin Show",
        "Season 1",
        &[("Twin Show SP45.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = all_files(&db, source).remove(0);
    assert_eq!(file.match_state, FileMatchState::Pending);
    let group = groups(&db, source)
        .into_iter()
        .next()
        .expect("review group");
    assert_eq!(group.reason, ReviewReason::Offline);
}

#[tokio::test]
async fn follow_show_marks_completion_when_season_fetch_fails() {
    let catalog = Catalog::default().show(
        FixtureShow::new(5108, "Follow Gap", 2020)
            .season(1, 2)
            .season(2, 2),
    );
    let base = catalog_handler(catalog);
    let fail_season_two = Arc::new(AtomicUsize::new(0));
    let flag = Arc::clone(&fail_season_two);
    let server = start_server(move |request: Request| {
        if flag.load(Ordering::SeqCst) != 0 && request.path().contains("/season/2") {
            return velox_test_support::Response::json(
                500,
                serde_json::json!({"status_message": "boom"}),
            );
        }
        base(request)
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Follow Gap"]);
    show_season_folder(
        &fs,
        "Follow Gap",
        "Season 1",
        &[("Follow Gap S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    fail_season_two.store(1, Ordering::SeqCst);
    fs.set_folder(
        "Follow Gap",
        vec![
            fdir("Follow Gap", "Season 1"),
            fdir("Follow Gap", "Season 2"),
        ],
    );
    folder_with(
        &fs,
        "Follow Gap/Season 2",
        &[("Follow Gap S02E01.mkv", 101)],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Follow Gap/Season 2/Follow Gap S02E01.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    let show = db.get_show(link.episodes[0].show_id).unwrap().unwrap();
    assert!(show.needs_completion);
}

#[tokio::test]
async fn show_completion_keeps_flag_until_seasons_are_written() {
    let catalog = Catalog::default().show(FixtureShow::new(5109, "Late Season", 2020).season(1, 2));
    let base = catalog_handler(catalog);
    let fail_season = Arc::new(AtomicUsize::new(0));
    let flag = Arc::clone(&fail_season);
    let server = start_server(move |request: Request| {
        if flag.load(Ordering::SeqCst) != 0 && request.path().contains("/season/") {
            return velox_test_support::Response::json(
                500,
                serde_json::json!({"status_message": "boom"}),
            );
        }
        base(request)
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Late Season"]);
    fs.set_folder(
        "Late Season",
        vec![
            fdir("Late Season", "Season 1"),
            ffile("Late Season", "tvshow.nfo", 100, 100),
        ],
    );
    fs.set_file_bytes(
        "Late Season/tvshow.nfo",
        nfo_bytes(
            "<tvshow><title>Late Season</title><tmdbid>5109</tmdbid><year>2020</year></tvshow>",
        ),
    );
    folder_with(
        &fs,
        "Late Season/Season 1",
        &[("Late Season S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.shows_matched, 1);
    let file = all_files(&db, source).remove(0);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    let show_id = link.episodes[0].show_id;
    let show = db.get_show(show_id).unwrap().unwrap();
    assert!(show.needs_completion);
    fail_season.store(1, Ordering::SeqCst);
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let show = db.get_show(show_id).unwrap().unwrap();
    assert!(show.needs_completion);
}

#[tokio::test]
async fn new_episode_missing_metadata_retries_after_seven_days_at_most_four_times() {
    let catalog = Catalog::default().show(FixtureShow::new(5110, "Gap Show", 2020).season(1, 4));
    let base = catalog_handler(catalog);
    let season_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&season_calls);
    let server = start_server(move |request: Request| {
        let mut response = base(request.clone());
        if request.path().contains("/season/") {
            calls.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut value) = serde_json::from_slice::<Value>(&response.body) {
                if let Some(episodes) = value.get_mut("episodes").and_then(Value::as_array_mut) {
                    for episode in episodes {
                        if let Some(obj) = episode.as_object_mut() {
                            if obj.get("episode_number").and_then(Value::as_u64) == Some(2) {
                                obj.insert("name".into(), Value::Null);
                                obj.insert("overview".into(), Value::Null);
                            }
                        }
                    }
                }
                response.body = value.to_string().into_bytes();
                response.declared_length = None;
            }
        }
        response
    })
    .await;
    let (db, path) = temp_db("gap_show");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Gap Show"]);
    show_season_folder(
        &fs,
        "Gap Show",
        "Season 1",
        &[("Gap Show S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let first_calls = season_calls.load(Ordering::SeqCst);
    folder_with(
        &fs,
        "Gap Show/Season 1",
        &[("Gap Show S01E01.mkv", 100), ("Gap Show S01E02.mkv", 101)],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Gap Show/Season 1/Gap Show S01E02.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    let show_id = link.episodes[0].show_id;
    let show = db.get_show(show_id).unwrap().unwrap();
    assert!(
        show.needs_completion,
        "missing metadata should schedule completion"
    );
    let conn = rusqlite::Connection::open(&path).unwrap();
    let attempts: i64 = conn
        .query_row(
            "SELECT completion_attempts FROM shows WHERE id = ?1",
            rusqlite::params![show_id as i64],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attempts, 1, "first completion attempt should be counted");
    let after_first = season_calls.load(Ordering::SeqCst);
    let _ = first_calls;
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(
        season_calls.load(Ordering::SeqCst),
        after_first,
        "must wait seven days before retrying"
    );
    for attempt in 0..4 {
        conn.execute(
            "UPDATE shows SET completion_attempt_at_epoch_sec = completion_attempt_at_epoch_sec - 8 * 86400 WHERE id = ?1",
            rusqlite::params![show_id as i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE tmdb_season_cache SET fetched_at_epoch_sec = fetched_at_epoch_sec - 2 * 86400",
            [],
        )
        .unwrap();
        let before = season_calls.load(Ordering::SeqCst);
        run_pipeline(&db, &pipeline, &fs, source).await;
        let after = season_calls.load(Ordering::SeqCst);
        if attempt < 3 {
            assert!(
                after > before,
                "retry {attempt} should request season details"
            );
        } else {
            assert_eq!(after, before, "no more than four completion attempts");
        }
    }
    drop(conn);
    cleanup_db(&path);
}

#[tokio::test]
async fn service_errors_record_true_reason_and_retry_when_configured() {
    let catalog = Catalog::default().show(
        FixtureShow::new(5111, "Daily Signal", 2024)
            .season_with_dates(1, &[Some("2024-01-02"), Some("2024-01-09")]),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Daily Signal"]);
    folder_with(
        &fs,
        "Daily Signal",
        &[("Daily Signal 2024-01-09.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, velox_library::TmdbStatus::NotConfigured);
    let file = all_files(&db, source).remove(0);
    let group = groups(&db, source)
        .into_iter()
        .next()
        .expect("review group");
    assert_eq!(group.reason, ReviewReason::NotConfigured);
    assert_eq!(group.file_ids, vec![file.id]);
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, velox_library::TmdbStatus::Ok);
    let file = all_files(&db, source).remove(0);
    assert_eq!(file.match_state, FileMatchState::Auto);
    assert!(groups(&db, source).is_empty());
}

#[tokio::test]
async fn final_season_explicit_episode_beyond_count_is_accepted_when_appending() {
    let catalog = Catalog::default().show(
        FixtureShow::new(5112, "Final Chapter", 2020)
            .season(1, 6)
            .season(2, 6)
            .season(3, 6),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Final Chapter"]);
    show_season_folder(
        &fs,
        "Final Chapter",
        "Season 1",
        &[("Final Chapter S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    fs.set_folder(
        "Final Chapter",
        vec![
            fdir("Final Chapter", "Season 1"),
            fdir("Final Chapter", "Season 3"),
        ],
    );
    folder_with(
        &fs,
        "Final Chapter/Season 3",
        &[("Final Chapter S03E13 Final Season.mkv", 101)],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(
        &db,
        source,
        "Final Chapter/Season 3/Final Chapter S03E13 Final Season.mkv",
    );
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].season_number, 3);
    assert_eq!(link.episodes[0].episode_number, 13);
}

#[tokio::test]
async fn inconsistent_offsets_only_reject_regular_numbered_files() {
    let mut show_fixture = FixtureShow::new(5113, "Offset Show", 2020)
        .season(0, 1)
        .season(1, 12);
    show_fixture.seasons[1].episodes[0].air_date = Some("2024-02-01".into());
    let catalog = Catalog::default().show(show_fixture);
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Offset Show"]);
    show_season_folder(
        &fs,
        "Offset Show",
        "Season 1",
        &[
            ("Offset Show S01E01.mkv", 100),
            ("Offset Show S01E02.mkv", 101),
        ],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let first = file_by_locator(&db, source, "Offset Show/Season 1/Offset Show S01E01.mkv");
    let show_id = db.list_file_links(&[first.id]).unwrap()[0].episodes[0].show_id;
    let show = db.get_show(show_id).unwrap().unwrap();
    db.write_show_match(
        &[velox_model::library::ShowFile {
            file_id: first.id,
            season_number: 1,
            episode_numbers: vec![2],
        }],
        &velox_model::library::ShowScrape {
            title: show.title.clone(),
            original_title: show.original_title.clone(),
            sort_title: None,
            year: show.year,
            overview: None,
            rating: None,
            genres: Vec::new(),
            tmdb_id: show.tmdb_id,
            imdb_id: None,
            people: Vec::new(),
            images: Vec::new(),
        },
        velox_model::library::MatchOrigin::Manual,
    )
    .unwrap();
    folder_with(
        &fs,
        "Offset Show/Season 1",
        &[
            ("Offset Show S01E01.mkv", 100),
            ("Offset Show S01E02.mkv", 101),
            ("Offset Show S01E03.mkv", 102),
            ("Offset Show SP01.mkv", 103),
            ("Offset Show 2024-02-01.mkv", 104),
        ],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let special = file_by_locator(&db, source, "Offset Show/Season 1/Offset Show SP01.mkv");
    let date = file_by_locator(
        &db,
        source,
        "Offset Show/Season 1/Offset Show 2024-02-01.mkv",
    );
    let regular = file_by_locator(&db, source, "Offset Show/Season 1/Offset Show S01E03.mkv");
    assert_eq!(special.match_state, FileMatchState::Auto);
    assert_eq!(date.match_state, FileMatchState::Auto);
    assert_eq!(regular.match_state, FileMatchState::Pending);
}

#[tokio::test]
async fn new_file_with_other_tmdb_id_uses_normal_flow_for_auto_and_follows_manual() {
    let catalog = Catalog::default()
        .show(FixtureShow::new(5114, "Twin Show", 2020).season(1, 4))
        .show(FixtureShow::new(5115, "Twin Show", 2020).season(1, 4));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Twin Show"]);
    show_season_folder(
        &fs,
        "Twin Show",
        "Season 1",
        &[("Twin Show S01E01 {tmdb-5114}.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let first = file_by_locator(
        &db,
        source,
        "Twin Show/Season 1/Twin Show S01E01 {tmdb-5114}.mkv",
    );
    assert_eq!(first.match_state, FileMatchState::Auto);
    show_season_folder(
        &fs,
        "Twin Show",
        "Season 1",
        &[
            ("Twin Show S01E01 {tmdb-5114}.mkv", 100),
            ("Twin Show S01E02 {tmdb-5115}.mkv", 101),
        ],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let second = file_by_locator(
        &db,
        source,
        "Twin Show/Season 1/Twin Show S01E02 {tmdb-5115}.mkv",
    );
    assert_eq!(second.match_state, FileMatchState::Auto);
    let second_link = db.list_file_links(&[second.id]).unwrap().remove(0);
    assert_eq!(second_link.episodes[0].show_tmdb_id, Some(5115));

    // Now make the first file manual; the next conflicting file follows the manual choice.
    let first = file_by_locator(
        &db,
        source,
        "Twin Show/Season 1/Twin Show S01E01 {tmdb-5114}.mkv",
    );
    let link = db.list_file_links(&[first.id]).unwrap().remove(0);
    let show = db.get_show(link.episodes[0].show_id).unwrap().unwrap();
    db.write_show_match(
        &[velox_model::library::ShowFile {
            file_id: first.id,
            season_number: 1,
            episode_numbers: vec![1],
        }],
        &velox_model::library::ShowScrape {
            title: show.title.clone(),
            original_title: show.original_title.clone(),
            sort_title: None,
            year: show.year,
            overview: None,
            rating: None,
            genres: Vec::new(),
            tmdb_id: Some(5114),
            imdb_id: None,
            people: Vec::new(),
            images: Vec::new(),
        },
        velox_model::library::MatchOrigin::Manual,
    )
    .unwrap();
    folder_with(
        &fs,
        "Twin Show/Season 1",
        &[
            ("Twin Show S01E01 {tmdb-5114}.mkv", 100),
            ("Twin Show S01E02 {tmdb-5115}.mkv", 101),
            ("Twin Show S01E03 {tmdb-5115}.mkv", 102),
        ],
        &[],
    );
    // Remove second so the only existing file is manual on 5114.
    fs.set_folder(
        "Twin Show/Season 1",
        vec![
            ffile(
                "Twin Show/Season 1",
                "Twin Show S01E01 {tmdb-5114}.mkv",
                100,
                100,
            ),
            ffile(
                "Twin Show/Season 1",
                "Twin Show S01E03 {tmdb-5115}.mkv",
                102,
                100,
            ),
        ],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let third = file_by_locator(
        &db,
        source,
        "Twin Show/Season 1/Twin Show S01E03 {tmdb-5115}.mkv",
    );
    assert_eq!(third.match_state, FileMatchState::Auto);
    let third_link = db.list_file_links(&[third.id]).unwrap().remove(0);
    assert_eq!(third_link.episodes[0].show_tmdb_id, Some(5114));
}

#[tokio::test]
async fn show_accept_without_valid_files_disconnects_auto_links() {
    let catalog =
        Catalog::default().show(FixtureShow::new(5116, "Quiet Signal", 2020).season(1, 4));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Quiet Signal"]);
    let size = 1024 * 1024;
    show_season_folder(
        &fs,
        "Quiet Signal",
        "Season 1",
        &[("Quiet Signal S01E01.mkv", size)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let original = all_files(&db, source).remove(0);
    assert_eq!(original.match_state, FileMatchState::Auto);
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![ffile(
            "Quiet Signal/Season 1",
            "Quiet Signal OVA.mkv",
            size,
            100,
        )],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let renamed = file_by_locator(&db, source, "Quiet Signal/Season 1/Quiet Signal OVA.mkv");
    assert_eq!(renamed.id, original.id);
    let link = db.list_file_links(&[renamed.id]).unwrap().remove(0);
    assert!(
        link.episodes.is_empty(),
        "old auto episode link should be removed"
    );
}

#[tokio::test]
async fn different_special_labels_with_same_number_require_review() {
    let catalog = Catalog::default().show(
        FixtureShow::new(5117, "Special Show", 2020)
            .season(0, 2)
            .season(1, 2),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Special Show"]);
    show_season_folder(
        &fs,
        "Special Show",
        "Season 1",
        &[
            ("Special Show OVA 1.mkv", 100),
            ("Special Show SP 1.mkv", 101),
        ],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let files = all_files(&db, source);
    assert_eq!(files.len(), 2);
    let group = groups(&db, source)
        .into_iter()
        .next()
        .expect("review group");
    assert_eq!(group.file_ids.len(), 2);
    for file in &files {
        assert_eq!(file.match_state, FileMatchState::Pending);
    }
}

#[tokio::test]
async fn nfo_corrected_season_is_used_for_expected_season() {
    let catalog = Catalog::default().show(
        FixtureShow::new(5118, "Signal Show", 2020)
            .season(1, 6)
            .season(2, 6),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Signal Show"]);
    show_season_folder(
        &fs,
        "Signal Show",
        "Season 1",
        &[("Signal Show S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let existing = file_by_locator(&db, source, "Signal Show/Season 1/Signal Show S01E01.mkv");
    let existing_link = db.list_file_links(&[existing.id]).unwrap().remove(0);
    let existing_show = db
        .get_show(existing_link.episodes[0].show_id)
        .unwrap()
        .unwrap();
    db.write_show_match(
        &[velox_model::library::ShowFile {
            file_id: existing.id,
            season_number: 1,
            episode_numbers: vec![1],
        }],
        &velox_model::library::ShowScrape {
            title: existing_show.title.clone(),
            original_title: existing_show.original_title.clone(),
            sort_title: None,
            year: existing_show.year,
            overview: None,
            rating: None,
            genres: Vec::new(),
            tmdb_id: existing_show.tmdb_id,
            imdb_id: None,
            people: Vec::new(),
            images: Vec::new(),
        },
        velox_model::library::MatchOrigin::Manual,
    )
    .unwrap();
    folder_with(
        &fs,
        "Signal Show/Season 1",
        &[
            ("Signal Show S01E01.mkv", 100),
            ("Signal Show S01E02.mkv", 101),
        ],
        &[(
            "Signal Show S01E02.nfo",
            "<episodedetails><season>2</season><episode>1</episode><title>Corrected</title></episodedetails>",
        )],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Signal Show/Season 1/Signal Show S01E02.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].season_number, 2);
    assert_eq!(link.episodes[0].episode_number, 1);
}

#[tokio::test]
async fn same_day_two_parts_map_to_first_and_second_episode() {
    let catalog = Catalog::default().show(
        FixtureShow::new(5119, "Daily Bulletin", 2024)
            .season_with_dates(1, &[Some("2024-02-01"), Some("2024-02-01")]),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Daily Bulletin"]);
    folder_with(
        &fs,
        "Daily Bulletin",
        &[
            ("Daily Bulletin 2024-02-01 上.mkv", 100),
            ("Daily Bulletin 2024-02-01 下.mkv", 101),
        ],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let upper = file_by_locator(
        &db,
        source,
        "Daily Bulletin/Daily Bulletin 2024-02-01 上.mkv",
    );
    let lower = file_by_locator(
        &db,
        source,
        "Daily Bulletin/Daily Bulletin 2024-02-01 下.mkv",
    );
    assert_eq!(upper.match_state, FileMatchState::Auto);
    assert_eq!(lower.match_state, FileMatchState::Auto);
    let upper_ep = db.list_file_links(&[upper.id]).unwrap()[0].episodes[0].episode_number;
    let lower_ep = db.list_file_links(&[lower.id]).unwrap()[0].episodes[0].episode_number;
    assert_eq!((upper_ep, lower_ep), (1, 2));
}

#[tokio::test]
async fn appending_one_episode_reads_only_pending_nfo() {
    let catalog = Catalog::default().show(FixtureShow::new(5120, "Long Show", 2020).season(1, 30));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Long Show"]);
    let mut videos: Vec<(String, u64)> = Vec::new();
    let mut extras: Vec<(String, String)> = Vec::new();
    for ep in 1..=20u64 {
        let name = format!("Long Show S01E{ep:02}.mkv");
        videos.push((name.clone(), 100 + ep));
        extras.push((
            format!("Long Show S01E{ep:02}.nfo"),
            format!(
                "<episodedetails><season>1</season><episode>{ep}</episode><title>Ep {ep}</title></episodedetails>"
            ),
        ));
    }
    let video_refs: Vec<(&str, u64)> = videos.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let extra_refs: Vec<(&str, &str)> = extras
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    show_season_folder(&fs, "Long Show", "Season 1", &video_refs, &extra_refs);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(all_files(&db, source).len(), 20);
    videos.push(("Long Show S01E21.mkv".to_string(), 121));
    extras.push((
        "Long Show S01E21.nfo".to_string(),
        "<episodedetails><season>1</season><episode>21</episode><title>Ep 21</title></episodedetails>"
            .to_string(),
    ));
    let video_refs: Vec<(&str, u64)> = videos.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let extra_refs: Vec<(&str, &str)> = extras
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    folder_with(&fs, "Long Show/Season 1", &video_refs, &extra_refs);
    fs.reset_io_counters();
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(report.episodes_linked >= 1);
    assert!(
        fs.read_calls() <= 3,
        "expected only the new episode NFO to be read, got {}",
        fs.read_calls()
    );
}

#[tokio::test]
async fn group_nfo_reads_are_parallel_up_to_eight() {
    let catalog = Catalog::default().show(FixtureShow::new(5121, "Fast Nfo", 2020).season(1, 12));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Fast Nfo"]);
    fs.set_folder(
        "Fast Nfo",
        vec![
            fdir("Fast Nfo", "Season 1"),
            ffile("Fast Nfo", "tvshow.nfo", 100, 100),
        ],
    );
    fs.set_file_bytes(
        "Fast Nfo/tvshow.nfo",
        nfo_bytes("<tvshow><title>Fast Nfo</title><tmdbid>5121</tmdbid><year>2020</year></tvshow>"),
    );
    let mut videos: Vec<(String, u64)> = Vec::new();
    let mut extras: Vec<(String, String)> = Vec::new();
    for ep in 1..=12u64 {
        videos.push((format!("Fast Nfo S01E{ep:02}.mkv"), 100 + ep));
        extras.push((
            format!("Fast Nfo S01E{ep:02}.nfo"),
            format!(
                "<episodedetails><season>1</season><episode>{ep}</episode><title>Ep {ep}</title></episodedetails>"
            ),
        ));
    }
    let video_refs: Vec<(&str, u64)> = videos.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let extra_refs: Vec<(&str, &str)> = extras
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    folder_with(&fs, "Fast Nfo/Season 1", &video_refs, &extra_refs);
    fs.set_read_delay(Duration::from_millis(80));
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.episodes_linked, 12);
    let active = fs.read_max_active();
    assert!(active >= 6, "NFO reads not parallel enough: {active}");
    assert!(active <= 8, "NFO reads exceeded global limit: {active}");
}

#[tokio::test]
async fn show_tmdb_404_records_completion_attempt() {
    let catalog = Catalog::default().show(FixtureShow::new(5122, "Gone Show", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let (db, path) = temp_db("show404");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Gone Show"]);
    fs.set_folder(
        "Gone Show",
        vec![
            fdir("Gone Show", "Season 1"),
            ffile("Gone Show", "tvshow.nfo", 100, 100),
        ],
    );
    fs.set_file_bytes(
        "Gone Show/tvshow.nfo",
        nfo_bytes(
            "<tvshow><title>Gone Show</title><tmdbid>999999</tmdbid><year>2020</year></tvshow>",
        ),
    );
    folder_with(
        &fs,
        "Gone Show/Season 1",
        &[("Gone Show S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let _ = &server;
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.shows_matched, 1);
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let first = run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(first.tmdb_requests > 0);
    let second = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(
        second.tmdb_requests, 0,
        "404 completion attempt must be remembered"
    );
    let conn = rusqlite::Connection::open(&path).unwrap();
    let attempt: Option<i64> = conn
        .query_row(
            "SELECT completion_attempt_at_epoch_sec FROM shows LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        attempt.is_some(),
        "show completion attempt time should be stored"
    );
    cleanup_db(&path);
}

#[tokio::test]
async fn changing_metadata_language_bypasses_cached_show_and_season() {
    let catalog = Catalog::default().show(FixtureShow::new(5123, "Lang Show", 2020).season(1, 4));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Lang Show"]);
    show_season_folder(
        &fs,
        "Lang Show",
        "Season 1",
        &[("Lang Show S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    server.requests.lock().unwrap().clear();
    folder_with(
        &fs,
        "Lang Show/Season 1",
        &[("Lang Show S01E01.mkv", 100), ("Lang Show S01E02.mkv", 101)],
        &[],
    );
    let client_zh = velox_metadata::TmdbClient::new(velox_metadata::TmdbConfig {
        api_base: format!("{}/3", server.base_url),
        image_base: format!("{}/img", server.base_url),
        credential: "test-key".into(),
        language: "zh-CN".into(),
        fallback_languages: Vec::new(),
        region: None,
    })
    .unwrap()
    .with_retry_base(Duration::from_millis(1));
    pipeline.set_tmdb(Some(client_zh));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let requests = server.requests.lock().unwrap().clone();
    assert!(
        requests.iter().any(|request| {
            request.query_pairs().get("language").map(String::as_str) == Some("zh-CN")
        }),
        "expected new language requests, got {:?}",
        requests
            .iter()
            .map(|r| r.target.clone())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn crashed_group_is_skipped_and_counted_in_files_done() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(5124, "Crash Group Film", 2020))
        .movie(FixtureMovie::new(5125, "Healthy Group Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(
        &fs,
        &["Crash Group Film (2020)", "Healthy Group Film (2020)"],
    );
    folder_with(
        &fs,
        "Crash Group Film (2020)",
        &[("Crash Group Film (2020).mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Crash Group Film</title><tmdbid>5124</tmdbid><year>2020</year></movie>",
        )],
    );
    folder_with(
        &fs,
        "Healthy Group Film (2020)",
        &[("Healthy Group Film (2020).mkv", 101)],
        &[],
    );
    fs.set_panic_read("Crash Group Film (2020)/movie.nfo");
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let progress = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&progress);
    let report = pipeline
        .run(
            source,
            fs,
            "",
            tokio_util::sync::CancellationToken::new(),
            move |p| {
                sink.lock().unwrap().push(p);
            },
        )
        .await
        .unwrap();
    assert_eq!(report.skipped_groups, 1);
    assert_eq!(report.movies_matched, 1);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let events = progress.lock().unwrap().clone();
    let last = events.last().expect("progress event");
    assert_eq!(last.files_done, last.files_total);
    assert!(last.files_total >= 2);
}
