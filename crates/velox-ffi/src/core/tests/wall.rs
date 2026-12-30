//! The library wall follows a source that goes away and comes back.

use super::*;
use crate::library::{
    FfiLibraryCategory, FfiLibraryItem, FfiLibrarySort, FfiSectionLabel, FfiSortDirection,
};

async fn page(core: &FfiCore) -> Vec<FfiLibraryItem> {
    let query = FfiLibraryQuery::default();
    core.library().get_library_page(query).await.unwrap().items
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_stops_and_returns_changes_what_can_be_played() {
    let app = App::new();
    let server = Server::start().await;
    let addr = server.server.addr;
    let core = app.open().await;
    let movies = vec![FfiFolderSelection {
        path: "Movies".into(),
        kind: crate::library::FfiFolderKind::Movie,
    }];
    let connection = core
        .sources()
        .start_connect(server.draft("first"))
        .result()
        .await
        .unwrap();
    let source = connection
        .save("Server".into(), false, movies)
        .await
        .unwrap();
    until("first scan", || app.events.finished_scans() >= 1).await;

    let library = core.library();
    let items = page(&core).await;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| item.available));
    let overview = library.get_library_overview().await.unwrap();
    assert!(overview.has_sources);
    assert_eq!((overview.all_count, overview.movie_count), (2, 2));
    assert!(overview.offline_sources.is_empty());
    let films = FfiLibraryFilter {
        category: Some(FfiLibraryCategory::Movie),
        ..Default::default()
    };
    let sections = library
        .get_library_sections(films, FfiLibrarySort::Title, FfiSortDirection::Asc, 480)
        .await
        .unwrap();
    assert_eq!(sections.total, 2);
    assert_eq!(sections.sections[0].start_index, 0);
    assert!(matches!(
        sections.sections[0].label,
        FfiSectionLabel::Letter { .. }
    ));

    server.server.stop().await;
    let before = app.events.library_changes();
    let checked = core.sources().check(source.id, None).await;
    assert!(
        matches!(checked, Err(FfiSourceError::Offline)),
        "{checked:?}"
    );
    until("the change is announced", || {
        app.events.library_changes() > before
    })
    .await;
    assert!(page(&core).await.iter().all(|item| !item.available));
    let overview = library.get_library_overview().await.unwrap();
    assert_eq!(overview.all_count, 2, "offline titles stay listed");
    assert_eq!(overview.offline_sources.len(), 1);
    assert_eq!(overview.offline_sources[0].source_id, source.id);
    assert_eq!(overview.offline_sources[0].name, "Server");
    assert_eq!(overview.offline_sources[0].affected_count, 2);

    // Nothing is asked of the core from here on: it notices by itself.
    let before = app.events.library_changes();
    let _server = Server::start_on(Some(addr)).await;
    until("the source comes back", || {
        app.events.saw_state(&FfiSourceState::Online) && app.events.library_changes() > before
    })
    .await;
    let mut back = false;
    for _ in 0..200 {
        back = page(&core).await.iter().all(|item| item.available);
        if back {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(back, "titles can be played again");
    let overview = library.get_library_overview().await.unwrap();
    assert!(overview.offline_sources.is_empty());
}
