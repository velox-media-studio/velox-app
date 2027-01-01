use crate::common;

use common::*;
use std::sync::Arc;
use velox_library::LibraryPipeline;
use velox_model::library::{
    FileMatchState, FileTarget, FolderKind, MatchOrigin, MovieScrape, ReviewReason, ShowFile,
    ShowScrape,
};
use velox_test_support::{ffile, FakeFs};

fn movie_scrape(title: &str, year: u16, tmdb_id: u64) -> MovieScrape {
    MovieScrape {
        title: title.into(),
        original_title: None,
        sort_title: None,
        year: Some(year),
        overview: None,
        runtime_ms: None,
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(tmdb_id),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn show_scrape(title: &str, year: u16, tmdb_id: u64) -> ShowScrape {
    ShowScrape {
        title: title.into(),
        original_title: None,
        sort_title: None,
        year: Some(year),
        overview: None,
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(tmdb_id),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn set_modified(fs: &FakeFs, folder: &str, entries: Vec<velox_protocol::DirEntry>) {
    fs.set_folder(folder, entries);
}

#[tokio::test]
async fn new_movie_file_follows_manual_existing_movie() {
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
    run_pipeline(&db, &pipeline, &fs, source).await;
    let first = all_files(&db, source).remove(0);
    let outcome = db
        .write_movie_match(
            &[first.id],
            &movie_scrape("Harbor Film", 2020, 777),
            MatchOrigin::Manual,
        )
        .unwrap();
    let movie_id = outcome.item.unwrap().id;
    assert_eq!(
        all_files(&db, source)[0].match_state,
        FileMatchState::Manual
    );
    // Add a second version file in the same folder.
    set_modified(
        &fs,
        "Harbor Film (2020)",
        vec![
            ffile("Harbor Film (2020)", "Harbor Film (2020).mkv", 100, 100),
            ffile("Harbor Film (2020)", "Harbor Film (2020) 4K.mkv", 101, 101),
        ],
    );
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_requests, 0);
    assert_eq!(report.movies_matched, 1);
    assert!(groups(&db, source).is_empty());
    let files = all_files(&db, source);
    let second = files
        .iter()
        .find(|file| file.locator.ends_with("4K.mkv"))
        .unwrap();
    assert_eq!(second.match_state, FileMatchState::Auto);
    let link = db.list_file_links(&[second.id]).unwrap().remove(0);
    assert_eq!(link.movie_id, Some(movie_id));
    assert_eq!(
        db.list_file_links(&[first.id]).unwrap()[0].match_state,
        FileMatchState::Manual
    );
}

#[tokio::test]
async fn new_episode_follows_existing_and_manual_show_without_requests() {
    let catalog = Catalog::default().show(FixtureShow::new(401, "Quiet Signal", 2020).season(1, 4));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Quiet Signal"]);
    fs.set_folder(
        "Quiet Signal",
        vec![velox_test_support::fdir("Quiet Signal", "Season 1")],
    );
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![
            ffile("Quiet Signal/Season 1", "Quiet Signal S01E01.mkv", 100, 100),
            ffile("Quiet Signal/Season 1", "Quiet Signal S01E02.mkv", 100, 100),
        ],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let files = all_files(&db, source);
    let first = files
        .iter()
        .find(|f| f.locator.ends_with("E01.mkv"))
        .unwrap()
        .clone();
    let link = db.list_file_links(&[first.id]).unwrap().remove(0);
    let show_id = link.episodes[0].show_id;
    let ep1 = link.episodes[0].episode_id;
    let ep2 = db
        .list_file_links(&[files
            .iter()
            .find(|f| f.locator.ends_with("E02.mkv"))
            .unwrap()
            .id])
        .unwrap()[0]
        .episodes[0]
        .episode_id;
    // Turn the existing file into a manual link selected by the user.
    db.link_files(
        &[first.id],
        &FileTarget::Episodes(vec![ep1]),
        MatchOrigin::Manual,
    )
    .unwrap();
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![
            ffile("Quiet Signal/Season 1", "Quiet Signal S01E01.mkv", 100, 100),
            ffile("Quiet Signal/Season 1", "Quiet Signal S01E02.mkv", 100, 100),
            ffile("Quiet Signal/Season 1", "Quiet Signal S01E03.mkv", 100, 100),
        ],
    );
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(report.tmdb_requests, 0);
    assert_eq!(report.shows_matched, 1);
    assert_eq!(report.episodes_linked, 1);
    let new_file = all_files(&db, source)
        .into_iter()
        .find(|f| f.locator.ends_with("E03.mkv"))
        .unwrap();
    assert_eq!(new_file.match_state, FileMatchState::Auto);
    let new_link = db.list_file_links(&[new_file.id]).unwrap().remove(0);
    assert_eq!(new_link.episodes[0].show_id, show_id);
    assert_eq!(new_link.episodes[0].episode_number, 3);
    let _ = ep2;
}

#[tokio::test]
async fn shifted_episode_list_follows_offset_and_inconsistent_offsets_review() {
    let catalog = Catalog::default().show(FixtureShow::new(402, "Shift Show", 2020).season(1, 5));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Shift Show"]);
    fs.set_folder(
        "Shift Show",
        vec![velox_test_support::fdir("Shift Show", "S1")],
    );
    fs.set_folder(
        "Shift Show/S1",
        vec![ffile("Shift Show/S1", "Shift Show S01E01.mkv", 100, 100)],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = all_files(&db, source).remove(0);
    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
    let show_id = link.episodes[0].show_id;
    // Manually link E01 to S01E02 (+1 shift).
    db.write_show_match(
        &[ShowFile {
            file_id: file.id,
            season_number: 1,
            episode_numbers: vec![2],
        }],
        &show_scrape("Shift Show", 2020, 402),
        MatchOrigin::Manual,
    )
    .unwrap();
    let ep2_id = db.list_file_links(&[file.id]).unwrap()[0].episodes[0].episode_id;
    let _ = (show_id, ep2_id);
    fs.set_folder(
        "Shift Show/S1",
        vec![
            ffile("Shift Show/S1", "Shift Show S01E01.mkv", 100, 100),
            ffile("Shift Show/S1", "Shift Show S01E02.mkv", 100, 100),
        ],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let new_file = all_files(&db, source)
        .into_iter()
        .find(|f| f.locator.ends_with("E02.mkv"))
        .unwrap();
    let new_link = db.list_file_links(&[new_file.id]).unwrap().remove(0);
    assert_eq!(new_link.episodes[0].episode_number, 3);

    // Now make the existing offsets inconsistent and add another episode.
    db.write_show_match(
        &[ShowFile {
            file_id: new_file.id,
            season_number: 1,
            episode_numbers: vec![4],
        }],
        &show_scrape("Shift Show", 2020, 402),
        MatchOrigin::Manual,
    )
    .unwrap();
    fs.set_folder(
        "Shift Show/S1",
        vec![
            ffile("Shift Show/S1", "Shift Show S01E01.mkv", 100, 100),
            ffile("Shift Show/S1", "Shift Show S01E02.mkv", 100, 100),
            ffile("Shift Show/S1", "Shift Show S01E03.mkv", 100, 100),
        ],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let third = all_files(&db, source)
        .into_iter()
        .find(|f| f.locator.ends_with("E03.mkv"))
        .unwrap();
    assert_eq!(third.match_state, FileMatchState::Pending);
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::EpisodeUnknown);
    assert_eq!(group.known_show_tmdb_id, Some(402));
}

#[tokio::test]
async fn existing_files_pointing_to_two_shows_use_normal_matching() {
    let catalog = Catalog::default()
        .show(FixtureShow::new(501, "Dual Show", 2020).season(1, 4))
        .show(FixtureShow::new(502, "Other Show", 2020).season(1, 4));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Dual Show"]);
    fs.set_folder(
        "Dual Show",
        vec![velox_test_support::fdir("Dual Show", "Season 1")],
    );
    fs.set_folder(
        "Dual Show/Season 1",
        vec![
            ffile("Dual Show/Season 1", "Dual Show S01E01.mkv", 100, 100),
            ffile("Dual Show/Season 1", "Dual Show S01E02.mkv", 100, 100),
        ],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    run_pipeline(&db, &pipeline, &fs, source).await;
    let files = all_files(&db, source);
    let first = files
        .iter()
        .find(|f| f.locator.ends_with("E01.mkv"))
        .unwrap()
        .clone();
    let second = files
        .iter()
        .find(|f| f.locator.ends_with("E02.mkv"))
        .unwrap()
        .clone();
    db.write_show_match(
        &[ShowFile {
            file_id: first.id,
            season_number: 1,
            episode_numbers: vec![1],
        }],
        &show_scrape("Dual Show", 2020, 501),
        MatchOrigin::Manual,
    )
    .unwrap();
    db.write_show_match(
        &[ShowFile {
            file_id: second.id,
            season_number: 1,
            episode_numbers: vec![1],
        }],
        &show_scrape("Other Show", 2020, 502),
        MatchOrigin::Manual,
    )
    .unwrap();
    fs.set_folder(
        "Dual Show/Season 1",
        vec![
            ffile("Dual Show/Season 1", "Dual Show S01E01.mkv", 100, 100),
            ffile("Dual Show/Season 1", "Dual Show S01E02.mkv", 100, 100),
            ffile("Dual Show/Season 1", "Dual Show S01E03.mkv", 100, 100),
        ],
    );
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(report.tmdb_requests > 0);
    let third = all_files(&db, source)
        .into_iter()
        .find(|f| f.locator.ends_with("E03.mkv"))
        .unwrap();
    assert_eq!(third.match_state, FileMatchState::Auto);
    let third_link = db.list_file_links(&[third.id]).unwrap().remove(0);
    assert_eq!(third_link.episodes[0].show_tmdb_id, Some(501));
    // Manual links were not changed.
    let first_link = db.list_file_links(&[first.id]).unwrap().remove(0);
    let second_link = db.list_file_links(&[second.id]).unwrap().remove(0);
    assert_eq!(first_link.episodes[0].show_tmdb_id, Some(501));
    assert_eq!(second_link.episodes[0].show_tmdb_id, Some(502));
    assert_eq!(first_link.match_state, FileMatchState::Manual);
    assert_eq!(second_link.match_state, FileMatchState::Manual);
}

#[tokio::test]
async fn rename_correct_and_broken_during_rescan() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(601, "Old Harbor", 2020))
        .movie(FixtureMovie::new(602, "New Harbor", 2020))
        .movie(FixtureMovie::new(9999603, "Catalog Old Harbor", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Shelf"]);
    let size = 1024 * 1024;
    fs.set_folder(
        "Shelf",
        vec![ffile("Shelf", "Old Harbor (2020).mkv", size, 100)],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let original = all_files(&db, source).remove(0);
    let original_id = original.id;
    let old_movie_id = db.list_file_links(&[original.id]).unwrap()[0]
        .movie_id
        .unwrap();
    // Rename to a name that matches a different movie.
    fs.set_folder(
        "Shelf",
        vec![ffile("Shelf", "New Harbor (2020).mkv", size, 100)],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let moved = all_files(&db, source).remove(0);
    assert_eq!(moved.id, original_id);
    assert_eq!(moved.locator, "Shelf/New Harbor (2020).mkv");
    assert_eq!(moved.match_state, FileMatchState::Auto);
    let new_movie_id = db.list_file_links(&[moved.id]).unwrap()[0]
        .movie_id
        .unwrap();
    assert_ne!(new_movie_id, old_movie_id);
    assert!(db.get_movie(old_movie_id).unwrap().is_none());
    assert_eq!(
        db.get_movie(new_movie_id).unwrap().unwrap().tmdb_id,
        Some(602)
    );

    // Rename to an unknown name: old auto link must be disconnected and reviewed.
    fs.set_folder(
        "Shelf",
        vec![ffile("Shelf", "Unrecognizable Blob.mkv", size, 100)],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let broken = all_files(&db, source).remove(0);
    assert_eq!(broken.id, original_id);
    assert_eq!(broken.match_state, FileMatchState::Pending);
    let link = db.list_file_links(&[broken.id]).unwrap().remove(0);
    assert!(link.movie_id.is_none());
    assert!(db.get_movie(new_movie_id).unwrap().is_none());
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::NotFound);
    assert_eq!(group.file_ids, vec![broken.id]);
}

#[tokio::test]
async fn folder_move_preserves_id_and_retargets_match() {
    let catalog = Catalog::default().movie(FixtureMovie::new(611, "Harbor Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Shelf A"]);
    let size = 1024 * 1024;
    fs.set_folder(
        "Shelf A",
        vec![ffile("Shelf A", "Harbor Film (2020).mkv", size, 100)],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = all_files(&db, source).remove(0);
    let movie_id = db.list_file_links(&[file.id]).unwrap()[0].movie_id.unwrap();
    // Remove old folder and add the same content in a new folder.
    root_folders(&fs, &["Shelf B"]);
    fs.remove_folder("Shelf A");
    fs.set_folder(
        "Shelf B",
        vec![ffile("Shelf B", "Harbor Film (2020).mkv", size, 100)],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let moved = all_files(&db, source).remove(0);
    assert_eq!(moved.id, file.id);
    assert_eq!(moved.locator, "Shelf B/Harbor Film (2020).mkv");
    assert_eq!(moved.match_state, FileMatchState::Auto);
    assert_eq!(
        db.list_file_links(&[moved.id]).unwrap()[0].movie_id,
        Some(movie_id)
    );
}

#[tokio::test]
async fn nfo_added_and_edited_reevaluates_auto_match() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(621, "Film One", 2020))
        .movie(FixtureMovie::new(622, "Film Two", 2020))
        .movie(FixtureMovie::new(623, "Film Three", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Harbor (2020)"]);
    folder_with(&fs, "Harbor (2020)", &[("Harbor (2020).mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = all_files(&db, source).remove(0);
    // Naming filename Harbor doesn't match catalog? Make it match Film One via NFO.
    // Add an NFO linking to 622.
    folder_with(
        &fs,
        "Harbor (2020)",
        &[("Harbor (2020).mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Harbor</title><tmdbid>622</tmdbid><year>2020</year></movie>",
        )],
    );
    let report = run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(report.scan.attachments_changed);
    let linked = db.list_file_links(&[file.id]).unwrap().remove(0);
    let movie = db.get_movie(linked.movie_id.unwrap()).unwrap().unwrap();
    assert_eq!(movie.tmdb_id, Some(622));
    // Edit NFO to 623.
    folder_with(
        &fs,
        "Harbor (2020)",
        &[("Harbor (2020).mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Harbor</title><tmdbid>623</tmdbid><year>2020</year></movie>",
        )],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let linked = db.list_file_links(&[file.id]).unwrap().remove(0);
    let movie = db.get_movie(linked.movie_id.unwrap()).unwrap().unwrap();
    assert_eq!(movie.tmdb_id, Some(623));
}

#[tokio::test]
async fn folder_kind_change_resets_auto_and_ignored_to_pending() {
    let catalog = Catalog::default().movie(FixtureMovie::new(631, "Harbor Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Harbor Film (2020)", "Extras"]);
    folder_with(
        &fs,
        "Harbor Film (2020)",
        &[("Harbor Film (2020).mkv", 100)],
        &[],
    );
    folder_with(&fs, "Extras", &[("Making Of.mkv", 100)], &[]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let movie = file_by_locator(&db, source, "Harbor Film (2020)/Harbor Film (2020).mkv");
    let extra = file_by_locator(&db, source, "Extras/Making Of.mkv");
    assert_eq!(movie.match_state, FileMatchState::Auto);
    assert_eq!(extra.match_state, FileMatchState::Ignored);
    db.set_folder_in_library(source, "Harbor Film (2020)", true, FolderKind::Movie)
        .unwrap();
    db.set_folder_in_library(source, "Extras", true, FolderKind::Movie)
        .unwrap();
    assert_eq!(
        file_by_locator(&db, source, &movie.locator).match_state,
        FileMatchState::Pending
    );
    assert_eq!(
        file_by_locator(&db, source, &extra.locator).match_state,
        FileMatchState::Pending
    );
}

#[tokio::test]
async fn review_group_cleanup_for_link_delete_and_source_remove() {
    let catalog = Catalog::default().movie(FixtureMovie::new(641, "Harbor Film", 2020));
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
    let file = all_files(&db, source).remove(0);
    // Manual link removes the file and empty group.
    db.write_movie_match(
        &[file.id],
        &movie_scrape("Manual", 2020, 1),
        MatchOrigin::Manual,
    )
    .unwrap();
    assert!(groups(&db, source).is_empty());

    // New review group removed when the file disappears from the source.
    fs.set_folder(
        "Unknown Blob",
        vec![ffile("Unknown Blob", "Unknown Blob.mkv", 100, 100)],
    );
    db.restore_auto_match(&[file.id]).unwrap();
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(groups(&db, source).len(), 1);
    fs.remove_folder("Unknown Blob");
    root_folders(&fs, &["Anchor"]);
    folder_with(&fs, "Anchor", &[("Harbor Film (2020).mkv", 100)], &[]);
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(groups(&db, source).is_empty());

    // Source removal clears groups.
    root_folders(&fs, &["Anchor", "Unknown Two"]);
    folder_with(&fs, "Unknown Two", &[("Unknown Two.mkv", 100)], &[]);
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert!(!groups(&db, source).is_empty());
    db.remove_source(source).unwrap();
    assert!(groups(&db, source).is_empty());
}

#[tokio::test]
async fn rename_to_ambiguous_disconnects_old_auto_link_but_keeps_manual() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(2401, "Old Harbor", 2020))
        .movie(FixtureMovie::new(2402, "Twin Film", 2020))
        .movie(FixtureMovie::new(2403, "Twin Film", 2020));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Shelf"]);
    let size = 1024 * 1024;
    fs.set_folder(
        "Shelf",
        vec![ffile("Shelf", "Old Harbor (2020).mkv", size, 100)],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    let file = all_files(&db, source).remove(0);
    let old_movie = db.list_file_links(&[file.id]).unwrap()[0].movie_id.unwrap();
    fs.set_folder(
        "Shelf",
        vec![ffile("Shelf", "Twin Film (2020).mkv", size, 100)],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let moved = all_files(&db, source).remove(0);
    assert_eq!(moved.id, file.id);
    assert_eq!(moved.match_state, FileMatchState::Pending);
    assert!(db.list_file_links(&[moved.id]).unwrap()[0]
        .movie_id
        .is_none());
    assert!(db.get_movie(old_movie).unwrap().is_none());
    let group = groups(&db, source).into_iter().next().unwrap();
    assert_eq!(group.reason, ReviewReason::Ambiguous);
    assert_eq!(group.candidates.len(), 2);

    // Manual link survives even if the file is renamed to a bad name.
    let manual = db
        .write_movie_match(
            &[moved.id],
            &movie_scrape("Manual Film", 2020, 2401),
            MatchOrigin::Manual,
        )
        .unwrap();
    let manual_movie = manual.item.unwrap().id;
    fs.set_folder(
        "Shelf",
        vec![ffile("Shelf", "Unrecognizable Blob.mkv", size, 100)],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    let renamed = all_files(&db, source).remove(0);
    assert_eq!(renamed.match_state, FileMatchState::Manual);
    assert_eq!(
        db.list_file_links(&[renamed.id]).unwrap()[0].movie_id,
        Some(manual_movie)
    );
}
