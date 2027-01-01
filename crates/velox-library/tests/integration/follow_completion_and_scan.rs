use crate::common;

use common::*;
use rusqlite::params;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use velox_library::{LibraryError, LibraryOptions, LibraryPipeline, TmdbStatus};
use velox_metadata::{TmdbClient, TmdbConfig};
use velox_model::library::{
    FileMatchState, FolderKind, MatchOrigin, ReviewReason, ShowFile, ShowScrape,
};
use velox_storage::VeloxDatabase;
use velox_test_support::{fdir, ffile, FakeFolder, FakeFs, Request};

fn temp_db(tag: &str) -> (Arc<VeloxDatabase>, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!(
        "velox_follow_completion_{}_{}_{}.sqlite",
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

fn show_scrape(title: &str, tmdb_id: u64) -> ShowScrape {
    ShowScrape {
        title: title.into(),
        original_title: None,
        sort_title: None,
        year: Some(2020),
        overview: None,
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(tmdb_id),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn long_video_bytes(minutes: u32) -> Vec<u8> {
    let mut bytes = velox_test_support::sample_video_60s_bytes();
    if let Some(index) = bytes.windows(4).position(|window| window == b"mvhd") {
        let offset = index + 20;
        let duration = minutes * 60 * 1_000_000;
        bytes[offset..offset + 4].copy_from_slice(&duration.to_be_bytes());
    }
    bytes
}

#[tokio::test]
async fn special_episode_follows_existing_show_as_season_zero() {
    let catalog = Catalog::default().show(
        FixtureShow::new(410, "Lantern Show", 2020)
            .season(0, 3)
            .season(1, 4),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Lantern Show"]);
    fs.set_folder("Lantern Show", vec![fdir("Lantern Show", "Season 1")]);
    folder_with(
        &fs,
        "Lantern Show/Season 1",
        &[("Lantern Show S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    folder_with(
        &fs,
        "Lantern Show/Season 1",
        &[
            ("Lantern Show S01E01.mkv", 100),
            ("Lantern Show SP01.mkv", 101),
            ("Lantern Show S00E02.mkv", 102),
        ],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    for (name, season, episode) in [
        ("Lantern Show SP01.mkv", 0, 1),
        ("Lantern Show S00E02.mkv", 0, 2),
    ] {
        let file = file_by_locator(&db, source, &format!("Lantern Show/Season 1/{name}"));
        assert_eq!(file.match_state, FileMatchState::Auto, "{name}");
        let link = db.list_file_links(&[file.id]).unwrap().remove(0);
        assert_eq!(link.episodes.len(), 1, "{name}");
        assert_eq!(link.episodes[0].season_number, season, "{name}");
        assert_eq!(link.episodes[0].episode_number, episode, "{name}");
    }
    assert!(groups(&db, source).is_empty());
}

#[tokio::test]
async fn date_numbered_show_continues_without_review() {
    let catalog = Catalog::default().show(
        FixtureShow::new(411, "Weekly Journal", 2024).season_with_dates(
            1,
            &[Some("2024-01-02"), Some("2024-01-09"), Some("2024-01-16")],
        ),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Weekly Journal"]);
    folder_with(
        &fs,
        "Weekly Journal",
        &[("Weekly Journal 2024-01-02.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    folder_with(
        &fs,
        "Weekly Journal",
        &[
            ("Weekly Journal 2024-01-02.mkv", 100),
            ("Weekly Journal 2024-01-09.mkv", 101),
        ],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Weekly Journal/Weekly Journal 2024-01-09.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].episode_number, 2);
    assert!(groups(&db, source).is_empty());
}

#[tokio::test]
async fn unconfirmed_season_conversion_requires_review() {
    let catalog = Catalog::default().show(
        FixtureShow::new(412, "Offset Show", 2020)
            .season(1, 12)
            .season(2, 12),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Offset Show"]);
    fs.set_folder("Offset Show", vec![fdir("Offset Show", "Season 1")]);
    let mut files: Vec<(String, u64)> = (1..=12)
        .map(|ep| (format!("Offset Show S01E{ep:02}.mkv"), 100 + ep as u64))
        .collect();
    let refs: Vec<(&str, u64)> = files
        .iter()
        .map(|(name, size)| (name.as_str(), *size))
        .collect();
    folder_with(&fs, "Offset Show/Season 1", &refs, &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let extra = ("Offset Show S01E13.mkv".to_string(), 200);
    files.push(extra);
    let refs: Vec<(&str, u64)> = files
        .iter()
        .map(|(name, size)| (name.as_str(), *size))
        .collect();
    folder_with(&fs, "Offset Show/Season 1", &refs, &[]);
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Offset Show/Season 1/Offset Show S01E13.mkv");
    assert_eq!(file.match_state, FileMatchState::Pending);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::NeedsConversion);
    assert_eq!(group.known_show_tmdb_id, Some(412));

    // User confirms episode 13 as season 2 episode 1.
    let link = db
        .write_show_match(
            &[ShowFile {
                file_id: file.id,
                season_number: 2,
                episode_numbers: vec![1],
            }],
            &show_scrape("Offset Show", 412),
            MatchOrigin::Manual,
        )
        .unwrap();
    let _ = link;
    files.push(("Offset Show S01E14.mkv".to_string(), 201));
    let refs: Vec<(&str, u64)> = files
        .iter()
        .map(|(name, size)| (name.as_str(), *size))
        .collect();
    folder_with(&fs, "Offset Show/Season 1", &refs, &[]);
    run_pipeline(&db, &pipeline, &fs, source).await;
    let next = file_by_locator(&db, source, "Offset Show/Season 1/Offset Show S01E14.mkv");
    assert_eq!(next.match_state, FileMatchState::Auto);
    let next_link = db.list_file_links(&[next.id]).unwrap().remove(0);
    assert_eq!(next_link.episodes[0].season_number, 2);
    assert_eq!(next_link.episodes[0].episode_number, 2);
}

#[tokio::test]
async fn multi_episode_existing_file_still_follows_manual_show() {
    let catalog = Catalog::default()
        .show(FixtureShow::new(413, "Twin Signal", 2020).season(1, 3))
        .show({
            let mut show = FixtureShow::new(414, "Twin Signal", 2020).season(1, 3);
            show.popularity = 900.0;
            show
        });
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Twin Signal"]);
    fs.set_folder("Twin Signal", vec![fdir("Twin Signal", "Season 1")]);
    folder_with(
        &fs,
        "Twin Signal/Season 1",
        &[("Twin Signal S01E01-E02.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let existing = all_files(&db, source).remove(0);
    let outcome = db
        .write_show_match(
            &[ShowFile {
                file_id: existing.id,
                season_number: 1,
                episode_numbers: vec![1, 2],
            }],
            &show_scrape("Twin Signal", 413),
            MatchOrigin::Manual,
        )
        .unwrap();
    let show_id = outcome.item.unwrap().id;
    folder_with(
        &fs,
        "Twin Signal/Season 1",
        &[
            ("Twin Signal S01E01-E02.mkv", 100),
            ("Twin Signal S01E03.mkv", 101),
        ],
        &[],
    );
    let requests_before = server.requests.lock().unwrap().len();
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    let paths: Vec<String> = request_targets(&server)
        .into_iter()
        .skip(requests_before)
        .collect();
    assert!(
        !paths.iter().any(|path| path.contains("/search/")),
        "should not search again: {paths:?}"
    );
    assert_eq!(report.shows_matched, 1);
    let new_file = file_by_locator(&db, source, "Twin Signal/Season 1/Twin Signal S01E03.mkv");
    let link = db.list_file_links(&[new_file.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].show_id, show_id);
    assert_eq!(link.episodes[0].episode_number, 3);
}

#[tokio::test]
async fn show_without_tmdb_id_follows_by_filename_and_marks_completion() {
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Offline Signal"]);
    fs.set_folder("Offline Signal", vec![fdir("Offline Signal", "Season 1")]);
    fs.set_file_bytes(
        "Offline Signal/tvshow.nfo",
        nfo_bytes("<tvshow><title>Offline Signal</title><year>2020</year></tvshow>"),
    );
    fs.set_folder(
        "Offline Signal",
        vec![
            fdir("Offline Signal", "Season 1"),
            ffile("Offline Signal", "tvshow.nfo", 100, 100),
        ],
    );
    folder_with(
        &fs,
        "Offline Signal/Season 1",
        &[("Offline Signal S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    run_pipeline(&db, &pipeline, &fs, source).await;
    let first = file_by_locator(
        &db,
        source,
        "Offline Signal/Season 1/Offline Signal S01E01.mkv",
    );
    let show_id = db.list_file_links(&[first.id]).unwrap()[0].episodes[0].show_id;
    folder_with(
        &fs,
        "Offline Signal/Season 1",
        &[
            ("Offline Signal S01E01.mkv", 100),
            ("Offline Signal S01E02.mkv", 101),
        ],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let second = file_by_locator(
        &db,
        source,
        "Offline Signal/Season 1/Offline Signal S01E02.mkv",
    );
    assert_eq!(second.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[second.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].show_id, show_id);
    assert_eq!(link.episodes[0].episode_number, 2);
    assert!(db.get_show(show_id).unwrap().unwrap().needs_completion);
}

#[tokio::test]
async fn confirmed_conversion_follows_episode_25() {
    let catalog = Catalog::default().show(
        FixtureShow::new(415, "Run Show", 2020)
            .season(1, 12)
            .season(2, 12)
            .season(3, 12),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Run Show"]);
    let names: Vec<String> = (1..=24).map(|ep| format!("Run Show {ep:02}.mkv")).collect();
    let refs: Vec<(&str, u64)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), 100 + i as u64))
        .collect();
    folder_with(&fs, "Run Show", &refs, &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    run_pipeline(&db, &pipeline, &fs, source).await;
    let files = all_files(&db, source);
    for (index, ep) in (1..=12u32).enumerate() {
        let file = files
            .iter()
            .find(|f| f.locator.ends_with(&format!("{ep:02}.mkv")))
            .unwrap();
        db.write_show_match(
            &[ShowFile {
                file_id: file.id,
                season_number: 1,
                episode_numbers: vec![index as u32 + 1],
            }],
            &show_scrape("Run Show", 415),
            MatchOrigin::Manual,
        )
        .unwrap();
    }
    for (index, ep) in (13..=24u32).enumerate() {
        let file = files
            .iter()
            .find(|f| f.locator.ends_with(&format!("{ep:02}.mkv")))
            .unwrap();
        db.write_show_match(
            &[ShowFile {
                file_id: file.id,
                season_number: 2,
                episode_numbers: vec![index as u32 + 1],
            }],
            &show_scrape("Run Show", 415),
            MatchOrigin::Manual,
        )
        .unwrap();
    }
    let mut all_names = names.clone();
    all_names.push("Run Show 25.mkv".into());
    let refs: Vec<(&str, u64)> = all_names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), 100 + i as u64))
        .collect();
    folder_with(&fs, "Run Show", &refs, &[]);
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Run Show/Run Show 25.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].season_number, 3);
    assert_eq!(link.episodes[0].episode_number, 1);
}

#[tokio::test]
async fn single_episode_nfo_does_not_become_show_metadata() {
    let catalog = Catalog::default()
        .show({
            let mut show = FixtureShow::new(301, "Wrong Show", 2020).season(1, 2);
            show.popularity = 500.0;
            show
        })
        .show(FixtureShow::new(302, "Real Show", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Mystery"]);
    folder_with(
        &fs,
        "Mystery",
        &[("Mystery S01E01.mkv", 100)],
        &[(
            "Mystery S01E01.nfo",
            "<episodedetails><title>Pilot Episode</title><tmdbid>301</tmdbid><showtitle>Real Show</showtitle><season>1</season><episode>1</episode></episodedetails>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Mystery/Mystery S01E01.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    let show = db.get_show(link.episodes[0].show_id).unwrap().unwrap();
    assert_eq!(show.tmdb_id, Some(302));
    let episode = db
        .get_episode(link.episodes[0].episode_id)
        .unwrap()
        .unwrap();
    assert_eq!(episode.title, "Pilot Episode");
}

#[tokio::test]
async fn single_episode_nfo_offline_uses_show_title_for_group() {
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Mystery"]);
    folder_with(
        &fs,
        "Mystery",
        &[("Mystery S01E01.mkv", 100)],
        &[(
            "Mystery S01E01.nfo",
            "<episodedetails><title>Pilot Episode</title><tmdbid>301</tmdbid><showtitle>Offline Show</showtitle><season>1</season><episode>1</episode></episodedetails>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Mystery/Mystery S01E01.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    let show = db.get_show(link.episodes[0].show_id).unwrap().unwrap();
    assert_eq!(show.title, "Offline Show");
    assert_eq!(show.tmdb_id, None);
    let episode = db
        .get_episode(link.episodes[0].episode_id)
        .unwrap()
        .unwrap();
    assert_eq!(episode.title, "Pilot Episode");
}

#[tokio::test]
async fn missing_special_season_404_still_links_show() {
    let catalog = Catalog::default().show(FixtureShow::new(416, "No Specials", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["No Specials"]);
    fs.set_folder("No Specials", vec![fdir("No Specials", "Season 1")]);
    folder_with(
        &fs,
        "No Specials/Season 1",
        &[
            ("No Specials S01E01.mkv", 100),
            ("No Specials S00E05.mkv", 101),
        ],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.episodes_linked, 2);
    let special = file_by_locator(&db, source, "No Specials/Season 1/No Specials S00E05.mkv");
    assert_eq!(special.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[special.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].season_number, 0);
    assert_eq!(link.episodes[0].episode_number, 5);
    let second = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(second.tmdb_requests, 0);
}

#[tokio::test]
async fn first_scan_merges_sibling_season_pending_into_one_group() {
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Mystery Show"]);
    fs.set_folder(
        "Mystery Show",
        vec![
            fdir("Mystery Show", "Season 1"),
            fdir("Mystery Show", "Season 2"),
        ],
    );
    fs.set_folder(
        "Mystery Show/Season 1",
        vec![ffile(
            "Mystery Show/Season 1",
            "Mystery Show S01E01.mkv",
            100,
            100,
        )],
    );
    let mut slow = FakeFolder::new(vec![ffile(
        "Mystery Show/Season 2",
        "Mystery Show S02E01.mkv",
        100,
        100,
    )]);
    slow.list_delay = Duration::from_millis(350);
    fs.set_folder_config("Mystery Show/Season 2", slow);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    run_pipeline(&db, &pipeline, &fs, source).await;
    let groups = groups(&db, source);
    assert_eq!(groups.len(), 1, "groups: {groups:?}");
    assert_eq!(groups[0].file_ids.len(), 2);
}

#[tokio::test]
async fn post_scan_sweep_matches_pending_file_missing_from_review() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(417, "Late Entry", 2020))
        .movie(FixtureMovie::new(450, "Early Bird", 2020));
    let server = start_tmdb(catalog).await;
    let (db, path) = temp_db("sweep");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Late Folder", "Slow Folder"]);
    folder_with(&fs, "Late Folder", &[("Late Entry (2020).mkv", 100)], &[]);
    let mut slow = FakeFolder::new(vec![ffile("Slow Folder", "other.mkv", 100, 100)]);
    slow.list_delay = Duration::from_millis(350);
    fs.set_folder_config("Slow Folder", slow);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let db_insert = Arc::clone(&db);
    let path_insert = path.clone();
    let inserter = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let extra = db_insert
            .register_file(source, "Late Folder/Early Bird (2020).mkv")
            .unwrap();
        let conn = rusqlite::Connection::open(&path_insert).unwrap();
        conn.execute(
            "UPDATE files SET folder = 'Late Folder', in_library = 1, match_state = 'pending',
                    missing_since_epoch_sec = NULL WHERE id = ?1",
            params![extra as i64],
        )
        .unwrap();
    });
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    inserter.await.unwrap();
    assert!(report.tmdb_requests > 0);
    let early = file_by_locator(&db, source, "Late Folder/Early Bird (2020).mkv");
    assert_eq!(early.match_state, FileMatchState::Auto);
    clean_db_path(path);
}
fn clean_db_path(path: std::path::PathBuf) {
    cleanup_db(&path);
}

#[tokio::test]
async fn group_confidence_uses_highest_file() {
    let catalog = Catalog::default().show(FixtureShow::new(418, "Quiet Signal", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Quiet Signal"]);
    fs.set_folder("Quiet Signal", vec![fdir("Quiet Signal", "Season 1")]);
    folder_with(
        &fs,
        "Quiet Signal/Season 1",
        &[("Quiet Signal S01E01.mkv", 100), ("Quiet Signal.mkv", 101)],
        &[],
    );
    db.set_folder_in_library(source, "Quiet Signal/Season 1", true, FolderKind::Show)
        .unwrap();
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let good = file_by_locator(&db, source, "Quiet Signal/Season 1/Quiet Signal S01E01.mkv");
    assert_eq!(good.match_state, FileMatchState::Auto);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::EpisodeUnknown);
    assert_eq!(group.known_show_tmdb_id, Some(418));
}

#[tokio::test]
async fn low_confidence_movie_auto_only_with_exact_title_runtime_and_duration() {
    let mut fixture = FixtureMovie::new(419, "孤帆", 2020);
    fixture.runtime_minutes = Some(45);
    let catalog = Catalog::default().movie(fixture);
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Unknowns"]);
    folder_with(&fs, "Unknowns", &[("孤帆.mkv", 100)], &[]);
    fs.set_file_bytes("Unknowns/孤帆.mkv", long_video_bytes(45));
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Unknowns/孤帆.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);

    // Short runtime stays in review.
    let mut short = FixtureMovie::new(420, "短片", 2020);
    short.runtime_minutes = Some(30);
    let catalog2 = Catalog::default().movie(short);
    let server2 = start_tmdb(catalog2).await;
    let db2 = memory_db();
    let source2 = create_source(&db2);
    let fs2 = Arc::new(FakeFs::new());
    root_folders(&fs2, &["Unknowns"]);
    folder_with(&fs2, "Unknowns", &[("短片.mkv", 100)], &[]);
    fs2.set_file_bytes("Unknowns/短片.mkv", long_video_bytes(20));
    let pipeline2 = LibraryPipeline::new(Arc::clone(&db2), pipeline_options());
    pipeline2.set_tmdb(Some(tmdb_client(&server2)));
    run_pipeline(&db2, &pipeline2, &fs2, source2).await;
    let short_file = file_by_locator(&db2, source2, "Unknowns/短片.mkv");
    assert_eq!(short_file.match_state, FileMatchState::Pending);
}

#[tokio::test]
async fn ambiguous_show_disambiguated_by_season_episode_capacity() {
    let catalog = Catalog::default()
        .show(FixtureShow::new(421, "Twin Show", 2020).season(1, 2))
        .show(FixtureShow::new(422, "Twin Show", 2020).season(1, 10));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Twin Show"]);
    fs.set_folder("Twin Show", vec![fdir("Twin Show", "Season 1")]);
    folder_with(
        &fs,
        "Twin Show/Season 1",
        &[("Twin Show S01E07.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "Twin Show/Season 1/Twin Show S01E07.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].show_tmdb_id, Some(422));
    assert_eq!(link.episodes[0].episode_number, 7);
}

#[tokio::test]
async fn show_root_uses_folder_title_and_finds_parent_tvshow_nfo() {
    let catalog = Catalog::default().show(FixtureShow::new(423, "Quiet Signal", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["静默信号"]);
    fs.set_file_bytes(
        "静默信号/tvshow.nfo",
        nfo_bytes(
            "<tvshow><title>Quiet Signal</title><tmdbid>423</tmdbid><year>2020</year></tvshow>",
        ),
    );
    fs.set_folder(
        "静默信号",
        vec![
            fdir("静默信号", "第一季"),
            ffile("静默信号", "tvshow.nfo", 100, 100),
        ],
    );
    fs.set_folder(
        "静默信号/第一季",
        vec![ffile(
            "静默信号/第一季",
            "Quiet Signal S01E01.mkv",
            100,
            100,
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(&db, source, "静默信号/第一季/Quiet Signal S01E01.mkv");
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].show_tmdb_id, Some(423));
}

#[tokio::test]
async fn final_season_running_number_maps_to_last_regular_season() {
    let catalog = Catalog::default().show(
        FixtureShow::new(424, "Final Chapter", 2020)
            .season(1, 6)
            .season(2, 6)
            .season(3, 6),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Final Chapter"]);
    folder_with(
        &fs,
        "Final Chapter",
        &[("Final Chapter Final Season - 01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = file_by_locator(
        &db,
        source,
        "Final Chapter/Final Chapter Final Season - 01.mkv",
    );
    assert_eq!(file.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    assert_eq!(link.episodes[0].season_number, 3);
    assert_eq!(link.episodes[0].episode_number, 1);
}

#[tokio::test]
async fn renamed_show_file_retries_unknown_episode_and_disconnects_auto() {
    let catalog = Catalog::default().show(
        FixtureShow::new(425, "Quiet Signal", 2020)
            .season(1, 6)
            .season(2, 6),
    );
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Quiet Signal"]);
    fs.set_folder("Quiet Signal", vec![fdir("Quiet Signal", "Season 1")]);
    let size = 1024 * 1024;
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![ffile(
            "Quiet Signal/Season 1",
            "Quiet Signal S01E01.mkv",
            size,
            100,
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let before = file_by_locator(&db, source, "Quiet Signal/Season 1/Quiet Signal S01E01.mkv");
    assert_eq!(before.match_state, FileMatchState::Auto);
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![ffile(
            "Quiet Signal/Season 1",
            "Quiet Signal S01E07.mkv",
            size,
            100,
        )],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let from = file_by_locator(&db, source, "Quiet Signal/Season 1/Quiet Signal S01E07.mkv");
    assert_eq!(from.id, before.id);
    assert_eq!(from.match_state, FileMatchState::Pending);
    let link = db.list_file_links(&[from.id]).unwrap().remove(0);
    assert!(link.episodes.is_empty());
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::NeedsConversion);
    let requests_before = server.requests.lock().unwrap().len();
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![ffile(
            "Quiet Signal/Season 1",
            "Quiet Signal S01E08.mkv",
            size,
            100,
        )],
    );
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(report.tmdb_requests > 0);
    assert!(server.requests.lock().unwrap().len() > requests_before);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::NeedsConversion);
}

#[tokio::test]
async fn rejected_key_still_accepts_nfo_direct_entries() {
    let server = start_tmdb(Catalog::default()).await;
    let bad_client = TmdbClient::new(TmdbConfig {
        api_base: format!("{}/3", server.base_url),
        image_base: format!("{}/img", server.base_url),
        credential: "wrong-key".into(),
        language: "en-US".into(),
        fallback_languages: Vec::new(),
        region: None,
    })
    .unwrap()
    .with_retry_base(Duration::from_millis(1));
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Offline Film (2020)"]);
    folder_with(
        &fs,
        "Offline Film (2020)",
        &[("Offline Film (2020).mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Offline Film</title><tmdbid>501</tmdbid><year>2020</year></movie>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(bad_client));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::KeyRejected);
    assert_eq!(report.movies_matched, 1);
    assert_eq!(
        file_by_locator(&db, source, "Offline Film (2020)/Offline Film (2020).mkv").match_state,
        FileMatchState::Auto
    );
}

#[tokio::test]
async fn stale_placeholder_season_is_refetched_when_episode_lacks_metadata() {
    let catalog = Catalog::default().show(FixtureShow::new(426, "Quiet Signal", 2020).season(1, 4));
    let base = catalog_handler(catalog);
    let season_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&season_calls);
    let server = velox_test_support::start_server(move |request: Request| {
        let mut response = base(request.clone());
        if request.path().contains("/season/") {
            calls.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut value) = serde_json::from_slice::<Value>(&response.body) {
                if let Some(episodes) = value.get_mut("episodes").and_then(Value::as_array_mut) {
                    for episode in episodes {
                        if let Some(obj) = episode.as_object_mut() {
                            obj.insert("overview".into(), Value::Null);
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
    let (db, path) = temp_db("stale_season");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Quiet Signal"]);
    fs.set_folder("Quiet Signal", vec![fdir("Quiet Signal", "Season 1")]);
    folder_with(
        &fs,
        "Quiet Signal/Season 1",
        &[("Quiet Signal S01E01.mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(season_calls.load(Ordering::SeqCst), 1);
    // Fresh cache is reused even without overview.
    folder_with(
        &fs,
        "Quiet Signal/Season 1",
        &[
            ("Quiet Signal S01E01.mkv", 100),
            ("Quiet Signal S01E02.mkv", 101),
        ],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(season_calls.load(Ordering::SeqCst), 1);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE tmdb_season_cache SET fetched_at_epoch_sec = fetched_at_epoch_sec - 2 * 86400",
        [],
    )
    .unwrap();
    drop(conn);
    folder_with(
        &fs,
        "Quiet Signal/Season 1",
        &[
            ("Quiet Signal S01E01.mkv", 100),
            ("Quiet Signal S01E02.mkv", 101),
            ("Quiet Signal S01E03.mkv", 102),
        ],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(season_calls.load(Ordering::SeqCst), 2);
    cleanup_db(&path);
}

#[tokio::test]
async fn nfo_title_with_slash_is_sanitized_not_dropped() {
    let catalog = Catalog::default().movie(FixtureMovie::new(427, "Harbor Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Unknown"]);
    folder_with(
        &fs,
        "Unknown",
        &[("clip.mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Harbor / Film</title><year>2020</year></movie>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(
        file_by_locator(&db, source, "Unknown/clip.mkv").match_state,
        FileMatchState::Auto
    );
}

#[tokio::test]
async fn disc_nfo_is_read_from_parent_and_review_uses_parent_folder() {
    let catalog = Catalog::default().movie(FixtureMovie::new(428, "Disc Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Disc Film"]);
    fs.set_file_bytes(
        "Disc Film/movie.nfo",
        nfo_bytes("<movie><title>Disc Film</title><tmdbid>428</tmdbid><year>2020</year></movie>"),
    );
    fs.set_folder(
        "Disc Film",
        vec![
            fdir("Disc Film", "BDMV"),
            ffile("Disc Film", "movie.nfo", 100, 100),
        ],
    );
    fs.set_folder("Disc Film/BDMV", vec![fdir("Disc Film/BDMV", "STREAM")]);
    fs.set_folder(
        "Disc Film/BDMV/STREAM",
        vec![
            ffile("Disc Film/BDMV/STREAM", "00001.m2ts", 100, 100),
            ffile("Disc Film/BDMV/STREAM", "00002.m2ts", 101, 100),
        ],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let files = all_files(&db, source);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].match_state, FileMatchState::Auto);

    let db2 = memory_db();
    let source2 = create_source(&db2);
    let fs2 = Arc::new(FakeFs::new());
    root_folders(&fs2, &["Unknown Disc"]);
    fs2.set_folder("Unknown Disc", vec![fdir("Unknown Disc", "BDMV")]);
    fs2.set_folder(
        "Unknown Disc/BDMV",
        vec![fdir("Unknown Disc/BDMV", "STREAM")],
    );
    fs2.set_folder(
        "Unknown Disc/BDMV/STREAM",
        vec![ffile("Unknown Disc/BDMV/STREAM", "00001.m2ts", 100, 100)],
    );
    let pipeline2 = LibraryPipeline::new(Arc::clone(&db2), pipeline_options());
    pipeline2.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db2, &pipeline2, &fs2, source2).await;
    let group = groups(&db2, source2).into_iter().next().unwrap();
    assert_eq!(group.folder, "Unknown Disc");
}

#[tokio::test]
async fn completion_retries_not_found_after_seven_days_only() {
    let (db, path) = temp_db("completion_retry");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Offline Film"]);
    folder_with(
        &fs,
        "Offline Film",
        &[("Offline Film.mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Offline Film</title><year>2020</year></movie>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    run_pipeline(&db, &pipeline, &fs, source).await;
    let server = start_tmdb(Catalog::default().movie(FixtureMovie::new(429, "Other", 2020))).await;
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let first = run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(first.tmdb_requests > 0);
    let second = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(second.tmdb_requests, 0);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE movies SET completion_attempt_at_epoch_sec = completion_attempt_at_epoch_sec - 8 * 86400",
        [],
    )
    .unwrap();
    drop(conn);
    let third = run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(third.tmdb_requests > 0);
    cleanup_db(&path);
}

#[tokio::test]
async fn completion_merges_duplicate_movie_with_same_tmdb_id() {
    let (db, path) = temp_db("completion_merge");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Copy A", "Copy B"]);
    folder_with(
        &fs,
        "Copy A",
        &[("Copy A.mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Local Alias</title><tmdbid>900</tmdbid><year>2020</year></movie>",
        )],
    );
    let catalog = Catalog::default().movie(FixtureMovie::new(900, "Duplicate Film", 2020));
    let server = start_tmdb(catalog).await;
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(db.get_library_page(&Default::default()).unwrap().total, 1);
    folder_with(
        &fs,
        "Copy B",
        &[("Local Copy.mkv", 101)],
        &[(
            "movie.nfo",
            "<movie><title>Duplicate Film</title><year>2020</year></movie>",
        )],
    );
    pipeline.set_tmdb(None);
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(db.get_library_page(&Default::default()).unwrap().total, 2);
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(db.get_library_page(&Default::default()).unwrap().total, 1);
    let files = all_files(&db, source);
    let ids: Vec<u64> = files
        .iter()
        .map(|file| db.list_file_links(&[file.id]).unwrap()[0].movie_id.unwrap())
        .collect();
    assert_eq!(ids[0], ids[1]);
    cleanup_db(&path);
}

#[tokio::test]
async fn interrupted_first_scan_rename_does_not_duplicate_files() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(430, "Alpha Film", 2020))
        .movie(FixtureMovie::new(431, "Slow Film", 2021));
    let server = start_tmdb(catalog).await;
    let (db, path) = temp_db("interrupt_rename");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Alpha Film (2020)", "Slow Folder"]);
    folder_with(
        &fs,
        "Alpha Film (2020)",
        &[("Alpha Film (2020).mkv", 100)],
        &[],
    );
    let mut slow = FakeFolder::new(vec![ffile("Slow Folder", "Slow Film (2021).mkv", 100, 100)]);
    slow.list_delay = Duration::from_millis(400);
    fs.set_folder_config("Slow Folder", slow);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let cancel = CancellationToken::new();
    let cancel_job = cancel.clone();
    let pipeline_job = Arc::clone(&pipeline);
    let fs_job = Arc::clone(&fs);
    let db_check = Arc::clone(&db);
    let runner = tokio::spawn(async move {
        pipeline_job
            .run(source, fs_job, "", cancel_job, |_| {})
            .await
            .unwrap()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while db_check
        .get_library_page(&Default::default())
        .unwrap()
        .total
        == 0
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.cancel();
    let first = runner.await.unwrap();
    assert_eq!(first.scan.outcome, velox_scan::ScanOutcome::Cancelled);
    // Rename the already scanned folder and finish.
    fs.remove_folder("Alpha Film (2020)");
    root_folders(&fs, &["Alpha Renamed", "Slow Folder"]);
    fs.set_folder(
        "Alpha Renamed",
        vec![ffile("Alpha Renamed", "Alpha Film (2020).mkv", 100, 100)],
    );
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.scan.outcome, velox_scan::ScanOutcome::Completed);
    let files = all_files(&db, source);
    let mut locators: Vec<&str> = files.iter().map(|file| file.locator.as_str()).collect();
    locators.sort_unstable();
    locators.dedup();
    assert_eq!(locators.len(), files.len());
    assert_eq!(
        files.len(),
        2,
        "files: {:?}",
        files
            .iter()
            .map(|f| (&f.locator, f.match_state))
            .collect::<Vec<_>>()
    );
    assert!(files
        .iter()
        .all(|file| file.match_state == FileMatchState::Auto));
    assert!(report.movies_matched >= 1);
    cleanup_db(&path);
}

#[tokio::test]
async fn single_group_write_failure_is_skipped_and_reported() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(432, "Broken Film", 2020))
        .movie(FixtureMovie::new(433, "Good Film", 2020));
    let server = start_tmdb(catalog).await;
    let (db, path) = temp_db("skip_group");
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
        &[("Good Film (2020).mkv", 101)],
        &[],
    );
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_broken_movie BEFORE INSERT ON movie_files
             WHEN (SELECT title FROM movies WHERE id = NEW.movie_id) = 'Broken Film'
             BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
        )
        .unwrap();
    }
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.skipped_groups, 1);
    assert_eq!(report.movies_matched, 1);
    assert_eq!(
        file_by_locator(&db, source, "Broken Film (2020)/Broken Film (2020).mkv").match_state,
        FileMatchState::Pending
    );
    assert_eq!(
        file_by_locator(&db, source, "Good Film (2020)/Good Film (2020).mkv").match_state,
        FileMatchState::Auto
    );
    cleanup_db(&path);
}

#[tokio::test]
async fn group_write_rolls_back_all_parts_on_failure() {
    let catalog = Catalog::default().show(FixtureShow::new(434, "Broken Show", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let (db, path) = temp_db("atomic_group");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Broken Show"]);
    fs.set_folder("Broken Show", vec![fdir("Broken Show", "Season 1")]);
    folder_with(
        &fs,
        "Broken Show/Season 1",
        &[("Broken Show S01E01.mkv", 100)],
        &[(
            "Broken Show S01E01.nfo",
            "<episodedetails><season>1</season><episode>1</episode><title>Boom</title></episodedetails>",
        )],
    );
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_episode BEFORE UPDATE OF title ON episodes
             WHEN NEW.title = 'Boom'
             BEGIN SELECT RAISE(ABORT, 'simulated group failure'); END;",
        )
        .unwrap();
    }
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.skipped_groups, 1);
    assert_eq!(report.shows_matched, 0);
    assert_eq!(db.get_library_page(&Default::default()).unwrap().total, 0);
    assert_eq!(
        file_by_locator(&db, source, "Broken Show/Season 1/Broken Show S01E01.mkv").match_state,
        FileMatchState::Pending
    );
    cleanup_db(&path);
}

#[tokio::test]
async fn muted_review_survives_disconnect_in_group_apply() {
    let catalog = Catalog::default().show(FixtureShow::new(435, "Quiet Signal", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Quiet Signal"]);
    fs.set_folder("Quiet Signal", vec![fdir("Quiet Signal", "Season 1")]);
    let size = 1024 * 1024;
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![ffile(
            "Quiet Signal/Season 1",
            "Quiet Signal S02E01.mkv",
            size,
            100,
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::EpisodeUnknown);
    db.set_review_muted(group.id, true).unwrap();
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![ffile(
            "Quiet Signal/Season 1",
            "Quiet Signal S02E02.mkv",
            size,
            100,
        )],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::EpisodeUnknown);
    assert!(group.muted);
}

#[tokio::test]
async fn dropping_futures_on_plain_thread_does_not_panic() {
    use std::future::Future;
    use std::task::{Context, Waker};
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Dropped"]);
    let pipeline: &'static Arc<LibraryPipeline> = Box::leak(Box::new(LibraryPipeline::new(
        Arc::clone(&db),
        pipeline_options(),
    )));
    let fut = pipeline.run(source, fs.clone(), "", CancellationToken::new(), |_| {});
    let mut fut = Box::pin(fut);
    {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let _ = fut.as_mut().poll(&mut cx);
    }
    std::thread::spawn(move || drop(fut)).join().unwrap();

    let coordinator: &'static Arc<velox_scan::ScanCoordinator> = Box::leak(Box::new(Arc::new(
        velox_scan::ScanCoordinator::new(Arc::clone(&db)),
    )));
    let maybe = coordinator.request(
        fs.clone(),
        source,
        "",
        velox_scan::ScanOptions::default(),
        CancellationToken::new(),
        |_| {},
    );
    let mut maybe = Box::pin(maybe);
    {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let _ = maybe.as_mut().poll(&mut cx);
    }
    std::thread::spawn(move || drop(maybe)).join().unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
}

#[tokio::test]
async fn source_not_found_error_keeps_its_type() {
    let db = memory_db();
    let fs = Arc::new(FakeFs::new());
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let error = pipeline
        .run(9999, fs, "", CancellationToken::new(), |_| {})
        .await
        .unwrap_err();
    match error {
        LibraryError::SourceNotFound { id } => assert_eq!(id, 9999),
        other => panic!("expected SourceNotFound, got {other:?}"),
    }
}

#[tokio::test]
async fn progress_total_grows_while_listing_is_running() {
    let catalog = Catalog::default().movie(FixtureMovie::new(436, "Slow Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Slow Folder"]);
    let mut slow = FakeFolder::new(vec![
        ffile("Slow Folder", "Slow Film (2020).mkv", 100, 100),
        ffile("Slow Folder", "extra.mkv", 100, 100),
    ]);
    slow.list_delay = Duration::from_millis(250);
    fs.set_folder_config("Slow Folder", slow);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let seen = Arc::new(AtomicUsize::new(0));
    let seen_clone = Arc::clone(&seen);
    pipeline
        .run(source, fs, "", CancellationToken::new(), move |progress| {
            if !progress.listing_done && progress.files_total >= 2 {
                seen_clone.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(seen.load(Ordering::SeqCst) > 0);
}

#[tokio::test]
async fn list_pending_files_in_folders_handles_many_folders() {
    let db = memory_db();
    let source = create_source(&db);
    let folders: Vec<String> = (0..33000).map(|i| format!("Folder {i}")).collect();
    let files = db.list_pending_files_in_folders(source, &folders).unwrap();
    assert!(files.is_empty());
}

#[tokio::test]
async fn matched_groups_are_written_before_run_finishes() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(437, "First Film", 2020))
        .movie(FixtureMovie::new(438, "Second Film", 2020));
    let base = catalog_handler(catalog);
    let server = velox_test_support::start_server(move |request: Request| {
        base(request).delay(Duration::from_millis(150))
    })
    .await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["First Film (2020)", "Second Film (2020)"]);
    folder_with(
        &fs,
        "First Film (2020)",
        &[("First Film (2020).mkv", 100)],
        &[],
    );
    folder_with(
        &fs,
        "Second Film (2020)",
        &[("Second Film (2020).mkv", 100)],
        &[],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let db_check = Arc::clone(&db);
    let pipeline_job = Arc::clone(&pipeline);
    let fs_job = Arc::clone(&fs);
    let run = tokio::spawn(async move {
        pipeline_job
            .run(source, fs_job, "", CancellationToken::new(), |_| {})
            .await
            .unwrap()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut early = false;
    while std::time::Instant::now() < deadline {
        if db_check
            .get_library_page(&Default::default())
            .unwrap()
            .total
            >= 1
        {
            early = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(early);
    let report = run.await.unwrap();
    assert_eq!(report.movies_matched, 2);
}

#[tokio::test]
async fn cancelled_run_keeps_already_written_groups_and_resumes() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(439, "Film A", 2020))
        .movie(FixtureMovie::new(440, "Film B", 2020))
        .movie(FixtureMovie::new(441, "Film C", 2020));
    let base = catalog_handler(catalog);
    let server = velox_test_support::start_server(move |request: Request| {
        base(request).delay(Duration::from_millis(120))
    })
    .await;
    let (db, path) = temp_db("cancel_keep");
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Film A (2020)", "Film B (2020)", "Film C (2020)"]);
    folder_with(&fs, "Film A (2020)", &[("Film A (2020).mkv", 100)], &[]);
    folder_with(&fs, "Film B (2020)", &[("Film B (2020).mkv", 100)], &[]);
    folder_with(&fs, "Film C (2020)", &[("Film C (2020).mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let cancel = CancellationToken::new();
    let cancel_job = cancel.clone();
    let pipeline_job = Arc::clone(&pipeline);
    let fs_job = Arc::clone(&fs);
    let db_check = Arc::clone(&db);
    let run = tokio::spawn(async move {
        pipeline_job
            .run(source, fs_job, "", cancel_job, |_| {})
            .await
            .unwrap()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while db_check
        .get_library_page(&Default::default())
        .unwrap()
        .total
        < 1
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.cancel();
    let _ = run.await.unwrap();
    let kept = db.get_library_page(&Default::default()).unwrap().total;
    assert!(kept >= 1);
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.scan.outcome, velox_scan::ScanOutcome::Completed);
    assert_eq!(db.get_library_page(&Default::default()).unwrap().total, 3);
    cleanup_db(&path);
}

#[tokio::test]
async fn scan_folder_json_output_lists_file_fields() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(442, "Json Film", 2020))
        .show(FixtureShow::new(443, "Json Show", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Json Film (2020)", "Json Show", "Unknown Blob"]);
    folder_with(
        &fs,
        "Json Film (2020)",
        &[("Json Film (2020).mkv", 100)],
        &[],
    );
    fs.set_folder("Json Show", vec![fdir("Json Show", "Season 1")]);
    folder_with(
        &fs,
        "Json Show/Season 1",
        &[("Json Show S01E01.mkv", 100)],
        &[],
    );
    folder_with(&fs, "Unknown Blob", &[("Unknown Blob.mkv", 101)], &[]);
    let pipeline = LibraryPipeline::new(
        Arc::clone(&db),
        LibraryOptions {
            scan: velox_scan::ScanOptions {
                min_video_bytes: 1,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let _ = run_pipeline(&db, &pipeline, &fs, source).await;
    let report = velox_library::file_report_value(&db, source).unwrap();
    let files = report["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    let movie = files
        .iter()
        .find(|item| item["path"] == "Json Film (2020)/Json Film (2020).mkv")
        .unwrap();
    assert_eq!(movie["status"], "auto");
    assert_eq!(movie["tmdb_id"], 442);
    assert_eq!(movie["title"], "Json Film");
    let episode = files
        .iter()
        .find(|item| item["path"] == "Json Show/Season 1/Json Show S01E01.mkv")
        .unwrap();
    assert_eq!(episode["season"], 1);
    assert_eq!(episode["episode"], 1);
    assert_eq!(episode["tmdb_id"], 443);
    let pending = files
        .iter()
        .find(|item| item["path"] == "Unknown Blob/Unknown Blob.mkv")
        .unwrap();
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["review_reason"], "not_found");
    assert_eq!(pending["group_index"], 1);
}

#[tokio::test]
async fn nfo_reads_run_concurrently_up_to_four() {
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    let mut roots = Vec::new();
    for i in 0..8 {
        let folder = format!("Film {i}");
        roots.push(folder.clone());
        folder_with(
            &fs,
            &folder,
            &[(&format!("Film {i}.mkv"), 100 + i)],
            &[(
                "movie.nfo",
                &format!(
                    "<movie><title>Film {i}</title><tmdbid>{}</tmdbid></movie>",
                    500 + i
                ),
            )],
        );
    }
    let root_refs: Vec<&str> = roots.iter().map(String::as_str).collect();
    root_folders(&fs, &root_refs);
    fs.set_read_delay(Duration::from_millis(80));
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.movies_matched, 8);
    assert!(
        fs.read_max_active() >= 2,
        "NFO reads did not overlap: {}",
        fs.read_max_active()
    );
}
