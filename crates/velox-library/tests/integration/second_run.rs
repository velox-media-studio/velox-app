use crate::common;

use common::*;
use std::sync::Arc;
use std::time::Duration;
use velox_library::LibraryPipeline;
use velox_model::library::FileMatchState;
use velox_test_support::{ffile, FakeFs};

#[tokio::test]
async fn second_unchanged_run_does_no_requests_reads_or_revision_but_updates_scan_time() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(2301, "Harbor Film", 2020))
        .show(FixtureShow::new(2302, "Quiet Signal", 2020).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(
        &fs,
        &[
            "Harbor Film (2020)",
            "Quiet Signal",
            "Extras",
            "Unknown Blob",
        ],
    );
    folder_with(
        &fs,
        "Harbor Film (2020)",
        &[("Harbor Film (2020).mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Harbor Film</title><tmdbid>2301</tmdbid><year>2020</year></movie>",
        )],
    );
    fs.set_folder(
        "Quiet Signal",
        vec![
            velox_test_support::fdir("Quiet Signal", "Season 1"),
            ffile("Quiet Signal", "tvshow.nfo", 100, 100),
        ],
    );
    fs.set_file_bytes(
        "Quiet Signal/tvshow.nfo",
        nfo_bytes(
            "<tvshow><title>Quiet Signal</title><tmdbid>2302</tmdbid><year>2020</year></tvshow>",
        ),
    );
    fs.set_folder(
        "Quiet Signal/Season 1",
        vec![
            ffile("Quiet Signal/Season 1", "Quiet Signal S01E01.mkv", 100, 100),
            ffile("Quiet Signal/Season 1", "Quiet Signal S01E02.mkv", 100, 100),
        ],
    );
    folder_with(&fs, "Extras", &[("Sample.mkv", 100)], &[]);
    folder_with(
        &fs,
        "Unknown Blob",
        &[("Unknown Blob.mkv", 100)],
        &[(
            "movie.nfo",
            "<movie><title>Wrong</title><year>1999</year></movie>",
        )],
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let first = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(first.scan.outcome, velox_scan::ScanOutcome::Completed);
    assert_eq!(first.movies_matched, 1);
    assert_eq!(first.shows_matched, 1);
    assert_eq!(first.files_ignored, 1);
    assert_eq!(first.files_in_review, 1);
    assert!(groups(&db, source).len() == 1);
    let first_time = db
        .get_source(source)
        .unwrap()
        .unwrap()
        .last_scan_at_epoch_sec
        .unwrap();
    let revision = db.get_library_page(&Default::default()).unwrap().revision;
    let requests = server.requests.lock().unwrap().len();
    fs.reset_io_counters();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let second = run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(second.tmdb_requests, 0);
    assert_eq!(server.requests.lock().unwrap().len(), requests);
    assert_eq!(fs.read_calls(), 0, "no NFO or other small file reads");
    assert_eq!(fs.open_calls(), 0, "no media probe opens");
    assert_eq!(
        db.get_library_page(&Default::default()).unwrap().revision,
        revision,
        "unchanged rescan must not bump revision"
    );
    let second_time = db
        .get_source(source)
        .unwrap()
        .unwrap()
        .last_scan_at_epoch_sec
        .unwrap();
    assert!(second_time > first_time);
    assert_eq!(groups(&db, source).len(), 1);
    assert_eq!(
        file_by_locator(&db, source, "Extras/Sample.mkv").match_state,
        FileMatchState::Ignored
    );
    assert_eq!(
        file_by_locator(&db, source, "Unknown Blob/Unknown Blob.mkv").match_state,
        FileMatchState::Pending
    );
}
