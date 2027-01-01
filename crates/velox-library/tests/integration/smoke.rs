use crate::common;

use common::*;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use velox_library::LibraryPipeline;
use velox_test_support::{ffile, FakeFs};

#[tokio::test]
async fn smoke_movie_and_show() {
    let catalog = Catalog::default()
        .movie(FixtureMovie::new(11, "Hidden Harbor", 2020))
        .show(FixtureShow::new(21, "Quiet Signal", 2019).season(1, 2));
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    fs.set_folder(
        "",
        vec![
            velox_test_support::fdir("", "Hidden Harbor (2020)"),
            velox_test_support::fdir("", "Quiet Signal"),
        ],
    );
    add_movie_folder(
        &fs,
        "Hidden Harbor (2020)",
        &[("Hidden Harbor (2020) 1080p.mkv", 100)],
    );
    fs.set_folder(
        "Quiet Signal",
        vec![
            velox_test_support::fdir("Quiet Signal", "Season 1"),
            ffile("Quiet Signal", "tvshow.nfo", 100, 100),
        ],
    );
    add_movie_folder(
        &fs,
        "Quiet Signal/Season 1",
        &[
            ("Quiet Signal S01E01.mkv", 100),
            ("Quiet Signal S01E02.mkv", 100),
        ],
    );
    fs.set_file_bytes(
        "Quiet Signal/tvshow.nfo",
        nfo_bytes("<tvshow><title>Quiet Signal</title><year>2019</year></tvshow>"),
    );
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let report = pipeline
        .run(source, fs, "", CancellationToken::new(), |_| {})
        .await
        .unwrap();
    println!("report {:?}", report);
    for file in all_files(&db, source) {
        println!(
            "file {} state {:?} movie {:?} shows {:?}",
            file.locator,
            file.match_state,
            db.list_file_links(&[file.id]).unwrap()[0].movie_id,
            db.list_file_links(&[file.id]).unwrap()[0].episodes
        );
    }
    for group in groups(&db, source) {
        println!("group {:?}", group);
    }
    assert_eq!(report.movies_matched, 1);
    assert_eq!(report.shows_matched, 1);
    assert_eq!(report.episodes_linked, 2);
}
