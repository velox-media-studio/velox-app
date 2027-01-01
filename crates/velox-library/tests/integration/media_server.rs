//! Importing Jellyfin and Emby libraries from a fake server. Every title here
//! is made up.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use velox_library::{LibraryOptions, LibraryPipeline, RunReport};
use velox_model::library::{FolderKind, LibraryFile, SourceKind};
use velox_scan::ScanOutcome;
use velox_sources::{
    Draft, FolderSelection, MemorySecretStore, PathLocalRoots, SourceManager, SourceManagerConfig,
};
use velox_storage::VeloxDatabase;
use velox_test_support::FakeFs;

use crate::common::{
    add_movie_folder, create_source, memory_db, pipeline_options, root_folders, run_pipeline,
};
use crate::fake_server::{FakeReply, FakeResponse, RecordedRequest, TestServer};

#[derive(Default)]
pub(crate) struct State {
    product: &'static str,
    version: &'static str,
    pub(crate) items: Vec<Value>,
    /// Cut the connection for pages starting here or later.
    drop_from: Option<usize>,
    /// Items a changed-since query returns.
    pub(crate) changed: Vec<String>,
    /// Changes the list once the first page of movies has been sent.
    pub(crate) delete_mid_list: Option<String>,
    pub(crate) add_mid_list: Option<Value>,
    /// Pages larger than this answer after the client has given up.
    pub(crate) slow_over: Option<usize>,
    pub(crate) progress: crate::server_progress::Fake,
}

pub(crate) fn movie(id: &str, name: &str, year: u32, tmdb: Option<u64>) -> Value {
    let ids = tmdb.map_or(json!({}), |id| json!({"Tmdb": id.to_string()}));
    json!({
        "Id": id, "Name": name, "Type": "Movie", "ProductionYear": year, "Parent": "films",
        "Overview": format!("Server text for {name}"), "CommunityRating": 7.5,
        "Genres": ["Drama"], "ProviderIds": ids,
        "People": [{"Name": "Ada Quill", "Type": "Director"}],
        "ImageTags": {"Primary": "tag-1"},
        "MediaSources": [{"Id": id, "Container": "mkv", "Size": 1000, "MediaStreams": [
            {"Type": "Video", "Index": 0, "Codec": "hevc", "Width": 3840, "Height": 2160,
             "VideoRangeType": "DOVIWithHDR10", "ExtendedVideoType": "DolbyVision"},
            {"Type": "Audio", "Index": 1, "Codec": "truehd", "Profile": "Dolby Atmos",
             "Channels": 8}
        ]}]
    })
}

pub(crate) fn show_items() -> Vec<Value> {
    let episode = |id: &str, number: u32, end: Option<u32>, location: &str| {
        json!({"Id": id, "Name": format!("Part {number}"), "Type": "Episode", "Parent": "shows",
               "SeriesId": "s1", "SeasonId": "se1", "ParentIndexNumber": 1,
               "IndexNumber": number, "IndexNumberEnd": end, "LocationType": location,
               "UserData": {"Played": number == 1, "LastPlayedDate": "2025-03-04T05:06:07Z"},
               "MediaSources": [{"Id": id, "Container": "mkv", "Size": 10}]})
    };
    vec![
        json!({"Id": "s1", "Name": "Harbor Notes", "Type": "Series", "Parent": "shows",
               "ProductionYear": 2019, "Overview": "A made up series."}),
        json!({"Id": "se1", "Name": "The Start", "Type": "Season", "Parent": "shows",
               "SeriesId": "s1", "IndexNumber": 1}),
        episode("e1", 1, None, "FileSystem"),
        episode("e2", 2, Some(3), "FileSystem"),
        episode("e4", 4, None, "Virtual"),
    ]
}

fn answer(state: &mut State, request: &RecordedRequest) -> FakeReply {
    let path = request.path.trim_start_matches("/emby");
    let ok = |value| FakeReply::Response(FakeResponse::json(200, value));
    if let Some(reply) = crate::server_progress::answer(state, request, path) {
        return reply;
    }
    match path {
        // Emby names no product.
        "/System/Info/Public" if state.product.starts_with("Emby") => ok(json!({
            "LocalAddresses": [], "RemoteAddresses": [], "ServerName": "Home",
            "Version": state.version, "Id": "server-1"})),
        "/System/Info/Public" => ok(json!({"ProductName": state.product,
            "Version": state.version, "Id": "server-1", "ServerName": "Home"})),
        "/Users/AuthenticateByName" => ok(json!({"AccessToken": "token-1",
            "ServerId": "server-1", "User": {"Id": "u1", "Name": "viewer"}})),
        "/Users/Me" | "/Users/u1" => ok(json!({"Id": "u1", "Name": "viewer"})),
        _ if path.ends_with("Views") => ok(json!({"Items": [
            {"Id": "films", "Name": "Films", "CollectionType": "movies"},
            {"Id": "shows", "Name": "Shows", "CollectionType": "tvshows"},
            {"Id": "mixed", "Name": "Mixed"},
            {"Id": "home", "Name": "Home videos", "CollectionType": "homevideos"}
        ]})),
        _ if path.ends_with("/Items") => {
            // Emby capitalizes what Jellyfin does not.
            let param = |name: &str| {
                let found = request
                    .query
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name));
                found.map(|(_, value)| value.as_str())
            };
            let parent = param("parentId").unwrap_or_default().to_string();
            let kinds = param("includeItemTypes").unwrap_or_default().to_string();
            let since = param("minDateLastSaved").is_some();
            let items: Vec<&Value> = state
                .items
                .iter()
                .filter(|item| item["Parent"] == parent.as_str())
                .filter(|item| kinds.contains(item["Type"].as_str().unwrap()))
                .filter(|item| !since || state.changed.iter().any(|id| item["Id"] == id.as_str()))
                .filter(|item| crate::server_progress::matches(item, param("filters")))
                .collect();
            let start: usize = param("startIndex").map_or(0, |v| v.parse().unwrap());
            let limit: usize = param("limit").map_or(usize::MAX, |v| v.parse().unwrap());
            if state.drop_from.is_some_and(|from| start >= from) {
                return FakeReply::Disconnect;
            }
            let total = items.len();
            let mut page: Vec<Value> = items.into_iter().skip(start).take(limit).cloned().collect();
            // Emby lists one version of an item unless asked for the others.
            let all_versions = param("fields")
                .is_some_and(|fields| fields.split(',').any(|one| one == "AlternateMediaSources"));
            if state.product.starts_with("Emby") && !all_versions {
                for item in &mut page {
                    if let Some(sources) = item["MediaSources"].as_array_mut() {
                        sources.truncate(1);
                    }
                }
            }
            let body = json!({"Items": page, "TotalRecordCount": total});
            if state.slow_over.is_some_and(|over| limit > over) {
                return FakeReply::Delay(Duration::from_secs(3), FakeResponse::json(200, body));
            }
            if kinds == "Movie" && start == 0 && total > limit {
                if let Some(id) = state.delete_mid_list.take() {
                    state.items.retain(|item| item["Id"] != id.as_str());
                }
                if let Some(item) = state.add_mid_list.take() {
                    state.items.push(item);
                }
            }
            ok(body)
        }
        _ => FakeReply::Response(FakeResponse::empty(404)),
    }
}

pub(crate) struct App {
    pub(crate) db: Arc<VeloxDatabase>,
    pub(crate) manager: Arc<SourceManager>,
    pub(crate) pipeline: Arc<LibraryPipeline>,
    pub(crate) state: Arc<Mutex<State>>,
    pub(crate) server: TestServer,
    pub(crate) source: u64,
}

impl App {
    pub(crate) async fn add(kind: SourceKind, db: Arc<VeloxDatabase>, items: Vec<Value>) -> Self {
        let (product, version) = match kind {
            SourceKind::Emby => ("Emby Server", "4.8.8.0"),
            _ => ("Jellyfin Server", "10.10.0"),
        };
        let state = Arc::new(Mutex::new(State {
            product,
            version,
            items,
            ..State::default()
        }));
        let shared = Arc::clone(&state);
        let server = TestServer::start(Arc::new(move |request| {
            answer(&mut shared.lock().unwrap(), request)
        }))
        .await;
        let manager = SourceManager::new_with_real_clock(
            Arc::clone(&db),
            MemorySecretStore::new(),
            Arc::new(PathLocalRoots),
            SourceManagerConfig {
                server_request_timeout: Duration::from_secs(1),
                ..SourceManagerConfig::default()
            },
        );
        let draft = Draft::new(kind, server.base_url())
            .with_username("viewer")
            .with_password("secret");
        let all = [FolderSelection {
            path: String::new(),
            kind: FolderKind::Auto,
        }];
        let connection = manager.connect(draft).await.unwrap();
        let source = connection.save("Home", false, &all).await.unwrap().id;
        let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
        Self {
            db,
            manager,
            pipeline,
            state,
            server,
            source,
        }
    }

    pub(crate) async fn import(&self, full: bool) -> RunReport {
        let server = self
            .manager
            .media_server(self.source)
            .await
            .unwrap()
            .unwrap();
        self.pipeline
            .run_server(
                self.source,
                server,
                "",
                full,
                CancellationToken::new(),
                |_| {},
            )
            .await
            .unwrap()
    }

    pub(crate) fn files(&self) -> Vec<LibraryFile> {
        self.db.list_library_files_for_source(self.source).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn both_servers_import_movies_shows_and_names() {
    for kind in [SourceKind::Jellyfin, SourceKind::Emby] {
        let mut items = vec![movie("m1", "Amber Lighthouse", 2019, Some(11))];
        items.extend(show_items());
        let mut mixed = movie("m2", "Paper Comet", 2021, None);
        mixed["Parent"] = "mixed".into();
        items.push(mixed);
        let app = App::add(kind, memory_db(), items).await;
        let report = app.import(true).await;
        assert_eq!(report.scan.outcome, ScanOutcome::Completed);
        assert_eq!((report.movies_matched, report.episodes_linked), (2, 2));

        let movie_id = app.db.find_movie_id_by_tmdb(11).unwrap().unwrap();
        let detail = app.db.get_movie_detail(movie_id).unwrap().unwrap();
        assert_eq!(
            detail.movie.overview.as_deref(),
            Some("Server text for Amber Lighthouse")
        );
        let files = app.files();
        assert_eq!(files.len(), 4, "the unaired episode has no file");
        assert!(files
            .iter()
            .any(|file| file.shown_path() == "Amber Lighthouse (2019).mkv"));
        assert!(files.iter().all(|file| file.display_name.is_some()));
        let watched = files
            .iter()
            .filter_map(|file| app.db.get_play_state(file.id).unwrap())
            .filter(|state| state.watched)
            .count();
        assert_eq!(watched, 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_merges_with_filed_films_and_leaves_them_as_they_were() {
    let db = memory_db();
    let local = create_source(&db);
    let fs = FakeFs::new();
    add_movie_folder(&fs, "Films", &[("Night Ferry (1988).mkv", 5_000)]);
    root_folders(&fs, &["Films"]);
    let options = LibraryOptions {
        library_from_names: true,
        ..pipeline_options()
    };
    let pipeline = LibraryPipeline::new(Arc::clone(&db), options);
    run_pipeline(&db, &pipeline, &Arc::new(fs), local).await;
    let id = db.list_library_files_for_source(local).unwrap()[0].id;
    let before = db.list_file_links(&[id]).unwrap();
    assert!(before[0].movie_id.is_some(), "filed from its name");

    let items = vec![
        movie("same", "Night Ferry", 1988, Some(21)),
        movie("other", "Night Ferry", 2022, Some(22)),
    ];
    let app = App::add(SourceKind::Jellyfin, Arc::clone(&db), items).await;
    app.import(true).await;
    let merged = db.find_movie_id_by_tmdb(21).unwrap().unwrap();
    let other = db.find_movie_id_by_tmdb(22).unwrap().unwrap();
    assert_ne!(merged, other, "same name, different years");
    let after = db.list_file_links(&[id]).unwrap();
    assert_eq!(after[0].movie_id, before[0].movie_id, "one entry");
    assert!(db
        .get_movie_detail(merged)
        .unwrap()
        .unwrap()
        .movie
        .overview
        .is_some());

    db.remove_source(app.source).unwrap();
    let movie = db.get_movie_detail(merged).unwrap().unwrap().movie;
    assert_eq!(
        (movie.title.as_str(), movie.year),
        ("Night Ferry", Some(1988))
    );
    assert_eq!((movie.overview, movie.tmdb_id), (None, None));
}

#[tokio::test(flavor = "multi_thread")]
async fn refreshes_are_small_and_an_interrupted_one_removes_nothing() {
    let items: Vec<Value> = (0..10_000)
        .map(|n| movie(&format!("m{n}"), &format!("Film {n}"), 2001, None))
        .collect();
    let app = App::add(SourceKind::Jellyfin, memory_db(), items).await;
    assert_eq!(app.import(true).await.movies_matched, 10_000);
    assert_eq!(app.files().len(), 10_000);
    app.server.take_recorded();

    // Nothing changed: one empty page of changes and the ids alone.
    let report = app.import(false).await;
    assert_eq!(report.movies_matched, 0);
    let pages = app
        .server
        .take_recorded()
        .iter()
        .filter(|request| request.path.ends_with("/Items"))
        .count();
    assert!(pages <= 62, "{pages} requests");
    assert_eq!(app.files().len(), 10_000);

    app.state.lock().unwrap().items.remove(0);
    app.state.lock().unwrap().drop_from = Some(400);
    let report = app.import(true).await;
    assert_eq!(report.scan.outcome, ScanOutcome::Offline);
    assert_eq!(app.files().len(), 10_000, "half a list proves nothing");

    app.state.lock().unwrap().drop_from = None;
    app.import(false).await;
    assert_eq!(app.files().len(), 9_999);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_version_of_a_film_is_imported_from_both_servers() {
    for kind in [SourceKind::Jellyfin, SourceKind::Emby] {
        let mut film = movie("two", "Night Ferry", 1988, None);
        film["MediaSources"] = json!([
            {"Id": "mediasource_1", "Name": "2160p", "Container": "mkv", "Size": 2000},
            {"Id": "mediasource_2", "Name": "1080p", "Container": "mkv", "Size": 1000}
        ]);
        let app = App::add(kind, memory_db(), vec![film]).await;
        app.import(true).await;
        assert_eq!(app.files().len(), 2, "{kind:?}");
    }
}
