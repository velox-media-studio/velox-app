use crate::common;

use common::*;
use std::sync::Arc;
use velox_library::LibraryPipeline;
use velox_model::library::{MatchStatus, ReviewReason};
use velox_test_support::FakeFs;

fn movie_nfo(tmdb: u64, title: &str, year: u16, plot: &str) -> String {
    format!(
        "<movie><title>{title}</title><year>{year}</year><plot>{plot}</plot><tmdbid>{tmdb}</tmdbid></movie>"
    )
}

#[tokio::test]
async fn nfo_fields_take_priority_and_tmdb_actors_fill_credit() {
    let mut fixture = FixtureMovie::new(101, "Catalog Title", 2020);
    fixture.original_title = Some("Catalog Original".into());
    fixture.cast = vec!["Actor One".into(), "Actor Two".into()];
    let catalog = Catalog::default().movie(fixture);
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Harbor (2020)"]);
    folder_with(
        &fs,
        "Harbor (2020)",
        &[("Harbor (2020).mkv", 100)],
        &[("movie.nfo", &movie_nfo(101, "Nfo Title", 2020, "Nfo plot"))],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.movies_matched, 1);
    let movies = db.get_library_page(&Default::default()).unwrap();
    let movie_id = movies.items[0].id;
    let movie = db.get_movie(movie_id).unwrap().unwrap();
    assert_eq!(movie.title, "Nfo Title");
    assert_eq!(movie.original_title.as_deref(), Some("Catalog Original"));
    assert_eq!(movie.overview.as_deref(), Some("Nfo plot"));
    assert_eq!(movie.rating, Some(7.5));
    assert_eq!(movie.runtime_ms, Some(6_000_000));
    assert_eq!(movie.tmdb_id, Some(101));
    let detail = db.get_movie_detail(movie_id).unwrap().unwrap();
    let names: Vec<&str> = detail
        .people
        .iter()
        .map(|p| p.person.name.as_str())
        .collect();
    assert!(names.contains(&"Actor One"));
    assert!(!names.contains(&"Nfo Actor"));
}

#[tokio::test]
async fn nfo_offline_direct_write_then_completion_preserves_nfo() {
    let mut fixture = FixtureMovie::new(102, "Catalog Better Title", 2020);
    fixture.original_title = Some("Catalog Original".into());
    fixture.cast = vec!["Actor One".into()];
    let catalog = Catalog::default().movie(fixture);
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Harbor (2020)"]);
    folder_with(
        &fs,
        "Harbor (2020)",
        &[("Harbor (2020).mkv", 100)],
        &[(
            "movie.nfo",
            &movie_nfo(102, "Offline Title", 2020, "Offline plot"),
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_status, velox_library::TmdbStatus::NotConfigured);
    assert_eq!(report.tmdb_requests, 0);
    let file = all_files(&db, source).remove(0);
    assert_eq!(file.match_state, velox_model::library::FileMatchState::Auto);
    let movie_id = db.list_file_links(&[file.id]).unwrap()[0].movie_id.unwrap();
    let movie = db.get_movie(movie_id).unwrap().unwrap();
    assert_eq!(movie.title, "Offline Title");
    assert!(movie.needs_completion);
    assert_eq!(movie.rating, None);

    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report2 = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report2.tmdb_status, velox_library::TmdbStatus::Ok);
    assert!(report2.tmdb_requests > 0);
    let movie = db.get_movie(movie_id).unwrap().unwrap();
    assert_eq!(movie.title, "Offline Title");
    assert_eq!(movie.overview.as_deref(), Some("Offline plot"));
    assert_eq!(movie.original_title.as_deref(), Some("Catalog Original"));
    assert_eq!(movie.rating, Some(7.5));
    assert!(!movie.needs_completion);
    assert_eq!(all_files(&db, source).len(), 1);
}

#[tokio::test]
async fn broken_and_oversized_nfo_are_ignored() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(111, "Harbor Film", 2020))
        .movie(FixtureMovie::new(112, "Second Film", 2021));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Harbor Film (2020)", "Second Film (2021)"]);
    folder_with(
        &fs,
        "Harbor Film (2020)",
        &[("Harbor Film (2020).mkv", 100)],
        &[("movie.nfo", "<movie><title>broken")],
    );
    let huge = format!(
        "<movie><title>{}</title></movie>",
        "x".repeat(2 * 1024 * 1024 + 10)
    );
    folder_with(
        &fs,
        "Second Film (2021)",
        &[("Second Film (2021).mkv", 100)],
        &[("movie.nfo", &huge)],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.movies_matched, 2);
    assert!(groups(&db, source).is_empty());
}

#[tokio::test]
async fn nfo_and_folder_tmdb_id_conflict_creates_two_candidates() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(201, "Catalog A", 2020))
        .movie(FixtureMovie::new(202, "Catalog B", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Conflict"]);
    folder_with(
        &fs,
        "Conflict",
        &[("Conflict.2020.{tmdb-201}.mkv", 100)],
        &[("movie.nfo", &movie_nfo(202, "Conflict", 2020, "Plot"))],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.movies_matched, 0);
    let group = groups(&db, source)
        .into_iter()
        .next()
        .expect("review group");
    assert_eq!(group.reason, ReviewReason::Ambiguous);
    let ids: Vec<u64> = group.candidates.iter().map(|c| c.tmdb_id).collect();
    assert!(ids.contains(&201));
    assert!(ids.contains(&202));
    let file = all_files(&db, source).remove(0);
    assert_eq!(
        file.match_state,
        velox_model::library::FileMatchState::Pending
    );
}

#[tokio::test]
async fn show_episode_nfo_numbering_overrides_filename() {
    let catalog = Catalog::default().show(FixtureShow::new(301, "Signal Show", 2020).season(1, 3));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Signal Show"]);
    fs.set_folder(
        "Signal Show",
        vec![
            velox_test_support::fdir("Signal Show", "Season 1"),
            velox_test_support::ffile("Signal Show", "tvshow.nfo", 100, 100),
        ],
    );
    fs.set_file_bytes(
        "Signal Show/tvshow.nfo",
        nfo_bytes(
            "<tvshow><title>Signal Show</title><tmdbid>301</tmdbid><year>2020</year></tvshow>",
        ),
    );
    fs.set_folder(
        "Signal Show/Season 1",
        vec![
            velox_test_support::ffile("Signal Show/Season 1", "Signal Show S01E01.mkv", 100, 100),
            velox_test_support::ffile("Signal Show/Season 1", "Signal Show S01E01.nfo", 100, 100),
        ],
    );
    fs.set_file_bytes(
        "Signal Show/Season 1/Signal Show S01E01.nfo",
        nfo_bytes("<episodedetails><season>1</season><episode>2</episode><title>Nfo Episode</title></episodedetails>"),
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.episodes_linked, 1);
    let file = all_files(&db, source).remove(0);
    let link = &db.list_file_links(&[file.id]).unwrap()[0];
    assert_eq!(link.episodes[0].episode_number, 2);
    let episode = db
        .get_episode(link.episodes[0].episode_id)
        .unwrap()
        .unwrap();
    assert_eq!(episode.title, "Nfo Episode");
}

#[tokio::test]
async fn show_offline_nfo_direct_and_completion() {
    let catalog = Catalog::default().show(FixtureShow::new(302, "Catalog Show", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Offline Show"]);
    fs.set_folder(
        "Offline Show",
        vec![
            velox_test_support::fdir("Offline Show", "Season 1"),
            velox_test_support::ffile("Offline Show", "tvshow.nfo", 100, 100),
        ],
    );
    fs.set_file_bytes(
        "Offline Show/tvshow.nfo",
        nfo_bytes("<tvshow><title>Offline Show</title><tmdbid>302</tmdbid><year>2020</year><plot>Offline show plot</plot></tvshow>"),
    );
    fs.set_folder(
        "Offline Show/Season 1",
        vec![velox_test_support::ffile(
            "Offline Show/Season 1",
            "Offline Show S01E01.mkv",
            100,
            100,
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.shows_matched, 1);
    let file = all_files(&db, source).remove(0);
    let link = &db.list_file_links(&[file.id]).unwrap()[0];
    let show_id = link.episodes[0].show_id;
    let show = db.get_show(show_id).unwrap().unwrap();
    assert_eq!(show.title, "Offline Show");
    assert_eq!(show.overview.as_deref(), Some("Offline show plot"));
    assert!(show.needs_completion);
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report2 = run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(report2.tmdb_requests > 0);
    let show = db.get_show(show_id).unwrap().unwrap();
    assert_eq!(show.title, "Offline Show");
    assert_eq!(show.overview.as_deref(), Some("Offline show plot"));
    assert_eq!(show.rating, Some(8.0));
    assert!(!show.needs_completion);
    assert_eq!(show.match_status, MatchStatus::Auto);
}
