//! Runs by hand: a large import, and the public demo server.

use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;
use tokio_util::sync::CancellationToken;
use velox_library::LibraryPipeline;
use velox_model::library::{FolderKind, LibraryQuery, SourceKind};
use velox_sources::{
    Draft, FolderSelection, MemorySecretStore, PathLocalRoots, SourceManager, SourceManagerConfig,
};
use velox_storage::VeloxDatabase;

use crate::common::{memory_db, pipeline_options};
use crate::media_server::{movie, App};

/// `cargo test --release -p velox-library --test integration
/// media_server_scale::ten_thousand -- --ignored --nocapture`
///
/// The fake server is in this process and counts towards its memory.
/// `VELOX_SETUP_ONLY=1` stops before the import, for comparison.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a timing"]
async fn ten_thousand_films() {
    let items: Vec<Value> = (0..10_000)
        .map(|n| movie(&format!("m{n}"), &format!("Film {n}"), 2001, None))
        .collect();
    let folder = std::env::temp_dir().join(format!("velox-scale-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let db = Arc::new(VeloxDatabase::open(folder.join("library.db")).unwrap());
    let app = App::add(SourceKind::Jellyfin, db, items).await;
    app.server.take_recorded();
    if std::env::var_os("VELOX_SETUP_ONLY").is_none() {
        for (what, full) in [("first", true), ("again", true), ("changes only", false)] {
            let started = Instant::now();
            app.import(full).await;
            let taken = started.elapsed().as_millis();
            let requests = app.server.take_recorded();
            let pages = requests
                .iter()
                .filter(|request| request.path.ends_with("/Items"))
                .count();
            println!(
                "{what}: {taken} ms, {pages} pages of {} requests",
                requests.len()
            );
        }
        assert_eq!(app.files().len(), 10_000);
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Reads the public demo server; writes nothing to it.
/// `VELOX_LIVE_JELLYFIN=1 cargo test -p velox-library --test integration
/// media_server_scale::demo -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires network access to https://demo.jellyfin.org/stable"]
async fn demo_server() {
    if std::env::var_os("VELOX_LIVE_JELLYFIN").is_none() {
        return;
    }
    let db = memory_db();
    let manager = SourceManager::new_with_real_clock(
        Arc::clone(&db),
        MemorySecretStore::new(),
        Arc::new(PathLocalRoots),
        SourceManagerConfig::default(),
    );
    let draft = Draft::new(SourceKind::Jellyfin, "https://demo.jellyfin.org/stable")
        .with_username("demo")
        .with_password("");
    let all = [FolderSelection {
        path: String::new(),
        kind: FolderKind::Auto,
    }];
    let connection = manager.connect(draft).await.unwrap();
    let source = connection.save("Demo", false, &all).await.unwrap().id;
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    for (what, full) in [("full", true), ("changes only", false)] {
        println!("== {what}");
        let started = Instant::now();
        let server = manager.media_server(source).await.unwrap().unwrap();
        let report = pipeline
            .run_server(source, server, "", full, CancellationToken::new(), |_| {})
            .await
            .unwrap();
        println!(
            "{what}: {} ms, {:?}, movies {}, episodes {}, missing {}",
            started.elapsed().as_millis(),
            report.scan.outcome,
            report.movies_matched,
            report.episodes_linked,
            report.scan.files_marked_missing,
        );
        let files = db.list_library_files_for_source(source).unwrap();
        let ids: Vec<u64> = files.iter().map(|file| file.id).collect();
        let links = db.list_file_links(&ids).unwrap();
        let mut movies: Vec<u64> = links.iter().filter_map(|link| link.movie_id).collect();
        let episodes = links.iter().flat_map(|link| link.episodes.iter());
        let mut shows: Vec<u64> = episodes.clone().map(|e| e.show_id).collect();
        for found in [&mut movies, &mut shows] {
            found.sort_unstable();
            found.dedup();
        }
        println!(
            "library: {} files, {} movies, {} shows, {} linked episodes",
            files.len(),
            movies.len(),
            shows.len(),
            episodes.count()
        );
    }
    println!("== remove");
    let started = Instant::now();
    manager.remove_source(source).await.unwrap();
    println!("removed in {} ms", started.elapsed().as_millis());
    let page = db.get_library_page(&LibraryQuery {
        limit: 100,
        ..Default::default()
    });
    let left: Vec<String> = page.unwrap().items.into_iter().map(|i| i.title).collect();
    println!("left on the walls: {left:?}");
    assert!(left.is_empty());
}
