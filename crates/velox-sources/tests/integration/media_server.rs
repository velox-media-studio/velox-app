//! Jellyfin and Emby sources against a fake server.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use velox_model::library::{FolderKind, SourceKind};
use velox_protocol::{EntryKind, ReadAheadBuffer, ReadAheadConfig};
use velox_sources::{
    ConnectionUpdate, Draft, FakeClock, FolderQuery, FolderSelection, MemorySecretStore,
    PathLocalRoots, SecretStore, ServerProblem, SourceError, SourceManager, SourceManagerConfig,
};
use velox_storage::VeloxDatabase;

use crate::fake_server::{FakeReply, FakeResponse, RecordedRequest, TestServer};

const PASSWORD: &str = "pw-7f3a91";
const USER: &str = "viewer-q81x";
const MOVIES: usize = 450;
/// A constant: building the bytes for every item of every page is slow enough
/// to time requests out.
const VIDEO_BYTES: u32 = 300_000;

struct Behaviour {
    product: &'static str,
    version: &'static str,
    server_id: &'static str,
    password: String,
    token: u32,
    disabled: bool,
    /// Stream requests to cut off without an answer.
    drop_streams: u32,
}

type Shared = Arc<Mutex<Behaviour>>;

fn behaviour(product: &'static str, version: &'static str) -> Shared {
    Arc::new(Mutex::new(Behaviour {
        product,
        version,
        server_id: "server-1",
        password: PASSWORD.into(),
        token: 1,
        disabled: false,
        drop_streams: 0,
    }))
}

fn video() -> Vec<u8> {
    (0..VIDEO_BYTES).map(|i| (i % 251) as u8).collect()
}

fn source(id: &str, tracks: Value) -> Value {
    json!({"Id": id, "Container": "mkv", "Size": VIDEO_BYTES, "Name": format!("cut {id}"),
           "MediaStreams": tracks})
}

fn movie(id: &str, name: &str) -> Value {
    json!({"Id": id, "Name": name, "Type": "Movie", "ProductionYear": 2001,
           "MediaSources": [source(id, json!([{"Type": "Video", "Index": 0}]))]})
}

fn movies() -> Vec<Value> {
    let tracks = json!([
        {"Type": "Video", "Index": 0},
        {"Type": "Subtitle", "Index": 2, "IsExternal": true, "Codec": "subrip", "Language": "eng"}
    ]);
    let mut items = vec![
        json!({"Id": "mv.1", "Name": "One/Two: 100% \u{7247}", "Type": "Movie",
               "ProductionYear": 2001, "ImageTags": {"Primary": "tag-1"},
               "MediaSources": [source("v1", tracks), source("v2", json!([]))]}),
        movie("long", &"\u{957f}".repeat(300)),
        json!({"Id": "disc", "Name": "Disc", "Type": "Movie",
               "MediaSources": [{"Id": "disc", "Container": "mkv", "VideoType": "Iso"}]}),
    ];
    items.extend((3..MOVIES).map(|i| movie(&format!("m{i}"), &format!("Film {i}"))));
    items
}

fn episode(id: &str, number: u32, season: Option<&str>) -> Value {
    json!({"Id": id, "Name": format!("Part {number}"), "Type": "Episode", "SeriesId": "s1",
           "SeasonId": season, "ParentIndexNumber": 1, "IndexNumber": number,
           "MediaSources": [source(id, json!([]))]})
}

fn page(items: Vec<Value>, request: &RecordedRequest) -> Value {
    let number = |name| {
        request
            .query_param(name)
            .and_then(|v| v.parse::<usize>().ok())
    };
    let total = items.len();
    let items: Vec<Value> = items
        .into_iter()
        .skip(number("StartIndex").unwrap_or(0))
        .take(number("Limit").unwrap_or(usize::MAX))
        .collect();
    json!({"Items": items, "TotalRecordCount": total})
}

fn answer(state: &Shared, request: &RecordedRequest) -> FakeResponse {
    let state = state.lock().unwrap();
    let path = request.path.trim_start_matches("/emby");
    let ok = |value| FakeResponse::json(200, value);
    if path == "/System/Info/Public" {
        return ok(
            json!({"ProductName": state.product, "Version": state.version,
                         "Id": state.server_id, "ServerName": "Home"}),
        );
    }
    let token = format!("tok-{}-secret", state.token);
    if path == "/Users/AuthenticateByName" {
        let body = request.body_json();
        if state.disabled {
            return FakeResponse::empty(403);
        }
        if body["Pw"] != state.password.as_str() {
            return FakeResponse::empty(401);
        }
        return ok(json!({"AccessToken": token, "ServerId": state.server_id,
                         "User": {"Id": "u1", "Name": USER}}));
    }
    let signed_in = request.headers.values().any(|v| v.contains(&token))
        || request.query.iter().any(|(_, v)| v == &token);
    if !signed_in {
        return FakeResponse::empty(401);
    }
    if path == "/Sessions/Logout" {
        return FakeResponse::empty(204);
    }
    if path == "/Users/Me" || path == "/Users/u1" {
        return ok(json!({"Id": "u1", "Name": USER}));
    }
    if path.ends_with("Views") {
        return ok(json!({"Items": [
            {"Id": "films", "Name": "Films", "CollectionType": "movies"},
            {"Id": "shows", "Name": "Shows", "CollectionType": "tvshows"},
            {"Id": "mixed", "Name": "Mixed"},
            {"Id": "home", "Name": "Home videos", "CollectionType": "homevideos"},
            {"Id": "music", "Name": "Music", "CollectionType": "music"}
        ]}));
    }
    let series = json!({"Id": "s1", "Name": "Series", "Type": "Series"});
    if path == "/Shows/s1/Seasons" {
        return ok(page(
            vec![json!({"Id": "se1", "Name": "The Start", "Type": "Season"})],
            request,
        ));
    }
    if path == "/Shows/s1/Episodes" {
        let mut episodes = vec![episode("e1", 1, Some("se1"))];
        let season = request
            .query_param("SeasonId")
            .or(request.query_param("seasonId"));
        if season.is_none() {
            episodes.push(episode("e2", 2, None));
        }
        return ok(page(episodes, request));
    }
    if path.ends_with("/Items") {
        let parent = request
            .query_param("ParentId")
            .or(request.query_param("parentId"));
        let kinds = request
            .query_param("IncludeItemTypes")
            .or(request.query_param("includeItemTypes"))
            .unwrap_or("");
        let items = match parent {
            Some("films") => movies(),
            Some("shows") => vec![series],
            Some("mixed") => [movie("mx", "Mixed film"), series]
                .into_iter()
                .filter(|item| kinds.contains(item["Type"].as_str().unwrap()))
                .collect(),
            _ => Vec::new(),
        };
        return ok(page(items, request));
    }
    if let Some((_, id)) = path.split_once("/Items/") {
        if id.ends_with("/Images/Primary") {
            return FakeResponse::text(200, "poster-bytes");
        }
        return match movies().into_iter().find(|item| item["Id"] == id) {
            Some(item) => ok(item),
            None => FakeResponse::empty(404),
        };
    }
    if path.contains("/Subtitles/2/") {
        return FakeResponse::text(200, "1\n00:00:01,000 --> 00:00:02,000\nhello\n");
    }
    if path.ends_with("/stream") {
        let data = video();
        let range = request.header("range").unwrap_or("bytes=0-");
        let (from, to) = range.trim_start_matches("bytes=").split_once('-').unwrap();
        let from: usize = from.parse().unwrap();
        let to: usize = to.parse().unwrap_or(data.len() - 1).min(data.len() - 1);
        return FakeResponse {
            status: 206,
            headers: vec![
                ("Content-Type".into(), "video/x-matroska".into()),
                ("Accept-Ranges".into(), "bytes".into()),
                (
                    "Content-Range".into(),
                    format!("bytes {from}-{to}/{}", data.len()),
                ),
            ],
            body: data[from..=to].to_vec(),
        };
    }
    FakeResponse::empty(404)
}

async fn serve(state: &Shared) -> TestServer {
    let state = Arc::clone(state);
    TestServer::start(Arc::new(move |request| {
        if request.path.ends_with("/stream") {
            let mut behaviour = state.lock().unwrap();
            if behaviour.drop_streams > 0 {
                behaviour.drop_streams -= 1;
                return FakeReply::Disconnect;
            }
        }
        FakeReply::Response(answer(&state, request))
    }))
    .await
}

struct App {
    manager: Arc<SourceManager>,
    secrets: Arc<MemorySecretStore>,
    db: Arc<VeloxDatabase>,
    cache: std::path::PathBuf,
}

fn app() -> App {
    let db = Arc::new(VeloxDatabase::open(":memory:").unwrap());
    let secrets = MemorySecretStore::new();
    let cache = std::env::temp_dir().join(format!("velox-ms-{}", uuid::Uuid::new_v4()));
    let config = SourceManagerConfig {
        cache_dir: Some(cache.clone()),
        ..SourceManagerConfig::default()
    };
    let manager = SourceManager::new_with_real_clock(
        Arc::clone(&db),
        secrets.clone(),
        Arc::new(PathLocalRoots),
        config,
    );
    App {
        manager,
        secrets,
        db,
        cache,
    }
}

fn draft(address: &str) -> Draft {
    Draft::new(SourceKind::Jellyfin, address)
        .with_username(USER)
        .with_password(PASSWORD)
}

async fn add(app: &App, address: &str) -> u64 {
    let connection = app.manager.connect(draft(address)).await.unwrap();
    let all = [FolderSelection {
        path: String::new(),
        kind: FolderKind::Auto,
    }];
    connection.save("Home", false, &all).await.unwrap().id
}

fn secret_names(app: &App) -> Vec<String> {
    let mut names = app.secrets.list().unwrap();
    names.sort();
    names
}

async fn list(app: &App, id: u64, path: &str) -> Vec<velox_protocol::DirEntry> {
    app.manager.folder_entries(id, path, None).await.unwrap()
}

fn names(entries: &[velox_protocol::DirEntry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.name.as_str()).collect()
}

fn logins(server: &TestServer) -> usize {
    server
        .recorded()
        .iter()
        .filter(|r| r.path.ends_with("AuthenticateByName"))
        .count()
}

async fn sign_in_browse_play_and_remove(product: &'static str, version: &'static str) {
    let state = behaviour(product, version);
    let server = serve(&state).await;
    let app = app();

    // The other type was chosen; what is there is saved.
    let connection = app
        .manager
        .connect(draft(&server.base_url()))
        .await
        .unwrap();
    let expected = if product.starts_with("Emby") {
        SourceKind::Emby
    } else {
        SourceKind::Jellyfin
    };
    assert_eq!(connection.kind(), expected);
    assert_eq!(connection.suggested_name().as_deref(), Some("Home"));
    assert!(connection.is_unencrypted());
    let offered = connection.suggest_folders().await.items;
    let shape: Vec<_> = offered
        .iter()
        .map(|f| (f.path.as_str(), f.kind, f.selected, f.locked))
        .collect();
    assert_eq!(
        shape,
        [
            ("films", Some(FolderKind::Movie), true, false),
            ("shows", Some(FolderKind::Show), true, false),
            ("mixed", Some(FolderKind::Auto), true, false),
            ("home", Some(FolderKind::Auto), false, false),
            ("music", None, false, true),
        ]
    );
    assert_eq!(offered[0].video_count, MOVIES as u64);
    assert_eq!((offered[2].video_count, offered[2].subfolder_count), (1, 1));

    let id = add(&app, &server.base_url()).await;
    assert_eq!(
        secret_names(&app).len(),
        2,
        "the password and the login session"
    );

    assert_eq!(
        names(&list(&app, id, "").await),
        ["Films", "Shows", "Mixed", "Home videos"]
    );
    let films = list(&app, id, "films").await;
    let videos: Vec<_> = films.iter().filter(|e| e.name.ends_with(".mkv")).collect();
    assert_eq!(videos.len(), MOVIES, "every page, two cuts less one disc");
    assert_eq!(films[0].path, "films/mv%2E1.v1.mkv");
    assert_eq!(films[0].name, "One-Two: 100% \u{7247} (2001) - cut v1.mkv");
    assert!(films
        .iter()
        .all(|e| e.name.len() <= 220 && e.path.starts_with("films/")));
    let disc = films
        .iter()
        .find(|e| e.path.starts_with("films/disc."))
        .unwrap();
    assert!(velox_sources::is_disc_path(&disc.path));
    assert!(app.manager.open_media(id, &disc.path).await.is_err());

    let shows = list(&app, id, "shows").await;
    assert_eq!(shows[0].path, "shows/s1");
    let series = list(&app, id, "shows/s1").await;
    assert_eq!(names(&series), ["The Start", "S01E02 - Part 2.mkv"]);
    assert_eq!(series[0].kind, EntryKind::Directory);
    assert_eq!(series[1].path, "shows/s1/e2.e2.mkv");
    assert_eq!(
        list(&app, id, "shows/s1/se1").await[0].path,
        "shows/s1/se1/e1.e1.mkv"
    );
    assert_eq!(
        names(&list(&app, id, "mixed").await),
        ["Mixed film (2001).mkv", "Series"]
    );
    assert_eq!(list(&app, id, "mixed/s1/se1").await.len(), 1);

    let file = app.manager.open_media(id, &films[0].path).await.unwrap();
    assert_eq!(file.content_length(), video().len() as u64);
    let read = file.read_at(100_000, 5000).await.unwrap();
    assert_eq!(&read[..], &video()[100_000..105_000]);

    let companions = app
        .manager
        .companion_entries(id, &films[0].path)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(companions.len(), 2);
    assert!(companions[1].name.ends_with("cut v1.eng.srt"));
    let subtitle = app
        .manager
        .read_small(id, &companions[1].path, 4096)
        .await
        .unwrap();
    assert!(subtitle.ends_with(b"hello\n"));
    let poster = velox_sources::image_path(&films[0].path, velox_sources::ServerImage::Primary);
    assert_eq!(poster, "films/mv%2E1.primary.jpg");
    let poster = app.manager.read_small(id, &poster, 4096).await.unwrap();
    assert_eq!(&poster[..], b"poster-bytes");

    // A refused token is replaced while the file is being read.
    let before = logins(&server);
    state.lock().unwrap().token += 1;
    let read = file.read_at(200_000, 5000).await.unwrap();
    assert_eq!(&read[..], &video()[200_000..205_000]);
    list(&app, id, "films").await;
    assert_eq!(logins(&server), before + 1);

    // Browsing is what writes the folder cache.
    let mut cursor = app
        .manager
        .open_folder(id, "films", FolderQuery::default())
        .await
        .unwrap();
    while cursor.next().await.is_some() {}
    nothing_secret_is_written(&app).await;
    // A kept listing gives the same paths, which are not made of the names.
    let paths = |entries: &[velox_protocol::DirEntry]| {
        let mut paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
        paths.sort();
        paths
    };
    assert_eq!(paths(&list(&app, id, "films").await), paths(&films));
    let offered = app.manager.suggest_folders(id).await.unwrap().items;
    assert_eq!(offered.len(), 5, "a saved server offers its libraries");
    app.manager.remove_source(id).await.unwrap();
    assert!(secret_names(&app).is_empty());
    for _ in 0..200 {
        if server.recorded().iter().any(|r| r.path.ends_with("Logout")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(server.recorded().iter().any(|r| r.path.ends_with("Logout")));
    let _ = std::fs::remove_dir_all(&app.cache);
}

fn cache_text(app: &App) -> String {
    let mut folders = vec![app.cache.clone()];
    let mut text = String::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                folders.push(entry.path());
            } else {
                text.push_str(&String::from_utf8_lossy(
                    &std::fs::read(entry.path()).unwrap(),
                ));
            }
        }
    }

    text
}

/// Neither the cache nor the source row holds a token, password or user name.
async fn nothing_secret_is_written(app: &App) {
    // The listing is written after it has been handed over.
    let mut text = cache_text(app);
    for _ in 0..200 {
        if text.contains("mv%2E1") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        text = cache_text(app);
    }
    assert!(text.contains("mv%2E1"), "the listing was cached");
    for secret in ["-secret", PASSWORD, USER] {
        assert!(!text.contains(secret), "cache holds a secret");
    }
    for source in app.db.list_sources().unwrap() {
        assert!(!source.options.contains(PASSWORD) && !source.options.contains("-secret"));
    }
}

#[tokio::test]
async fn jellyfin_from_sign_in_to_removal() {
    sign_in_browse_play_and_remove("Jellyfin Server", "10.10.0").await;
}

#[tokio::test]
async fn emby_from_sign_in_to_removal() {
    sign_in_browse_play_and_remove("Emby Server", "4.8.11.0").await;
}

#[tokio::test]
async fn each_failed_sign_in_has_its_own_reason() {
    let app = app();
    let failure = |address: String| {
        let manager = Arc::clone(&app.manager);
        async move {
            let error = manager.connect(draft(&address)).await.unwrap_err();
            let shown = format!("{error:?} {error}");
            for secret in ["-secret", PASSWORD, USER] {
                assert!(!shown.contains(secret), "{shown}");
            }
            error
        }
    };
    let state = behaviour("Jellyfin Server", "10.10.0");
    let server = serve(&state).await;
    state.lock().unwrap().password = "another".into();
    assert_eq!(failure(server.base_url()).await, SourceError::WrongPassword);
    state.lock().unwrap().disabled = true;
    assert_eq!(
        failure(server.base_url()).await,
        SourceError::Server(ServerProblem::AccountDisabled)
    );
    state.lock().unwrap().version = "10.8.0";
    assert!(matches!(
        failure(server.base_url()).await,
        SourceError::Server(ServerProblem::TooOld { .. })
    ));

    let web = TestServer::start(Arc::new(|_| {
        FakeReply::Response(FakeResponse::text(200, "<html></html>"))
    }))
    .await;
    assert_eq!(failure(web.base_url()).await, SourceError::NotAServer);

    let target = format!("{}/System/Info/Public", server.base_url());
    let moved = TestServer::start(Arc::new(move |_| {
        FakeReply::Response(FakeResponse::redirect(302, &target))
    }))
    .await;
    state.lock().unwrap().version = "10.10.0";
    assert!(matches!(
        failure(moved.base_url()).await,
        SourceError::Server(ServerProblem::AddressChanged { .. })
    ));

    let other = Arc::clone(&state);
    let tls = TestServer::start_tls(Arc::new(move |request| {
        FakeReply::Response(answer(&other, request))
    }))
    .await;
    assert!(matches!(
        failure(tls.secure_url()).await,
        SourceError::CertificateUntrusted(_)
    ));
    assert!(secret_names(&app).is_empty());
}

#[tokio::test]
async fn the_same_account_is_one_source_and_another_server_is_not() {
    let state = behaviour("Jellyfin Server", "10.10.0");
    let server = serve(&state).await;
    let app = app();
    state.lock().unwrap().password = String::new();
    let open = Draft::new(SourceKind::Jellyfin, server.base_url()).with_username(USER);
    let connection = app.manager.connect(open).await.unwrap();
    let id = connection.save("Home", false, &[]).await.unwrap().id;
    assert_eq!(secret_names(&app), [format!("velox.session.{id}")]);

    let second = server.base_url().replace("127.0.0.1", "localhost");
    let open = Draft::new(SourceKind::Jellyfin, second.clone()).with_username(USER);
    let connection = app.manager.connect(open).await.unwrap();
    assert_eq!(connection.existing_source_id(), Some(id));
    assert_eq!(
        connection.save("Again", false, &[]).await.unwrap_err(),
        SourceError::AlreadyExists { source_id: id }
    );

    state.lock().unwrap().server_id = "server-2";
    let before = logins(&server);
    let update = ConnectionUpdate {
        address: Some(second),
        ..ConnectionUpdate::default()
    };
    assert!(app.manager.update_connection(id, update).await.is_err());
    assert_eq!(
        app.manager.edit_problem(id),
        Some(ServerProblem::DifferentServer)
    );
    assert_eq!(
        app.manager.server_problem(id),
        None,
        "the saved source is as it was"
    );
    assert_eq!(logins(&server), before, "no password was sent there");
}

#[tokio::test]
async fn why_an_edit_failed_does_not_outlast_the_next_one() {
    let state = behaviour("Jellyfin Server", "10.10.0");
    let server = serve(&state).await;
    let app = app();
    let id = add(&app, &server.base_url()).await;

    let target = format!("{}/System/Info/Public", server.base_url());
    let moved = TestServer::start(Arc::new(move |_| {
        FakeReply::Response(FakeResponse::redirect(302, &target))
    }))
    .await;
    let to = |address: String, password: Option<&str>| ConnectionUpdate {
        address: Some(address),
        password: password.map(velox_sources::Secret::new),
        ..ConnectionUpdate::default()
    };
    let first = app
        .manager
        .update_connection(id, to(moved.base_url(), None))
        .await;
    assert!(first.is_err());
    assert!(matches!(
        app.manager.edit_problem(id),
        Some(ServerProblem::AddressChanged { .. })
    ));
    assert_eq!(app.manager.server_problem(id), None);

    let second = app
        .manager
        .update_connection(id, to(server.base_url(), Some("mistyped")))
        .await;
    assert_eq!(second.unwrap_err(), SourceError::WrongPassword);
    assert_eq!(app.manager.edit_problem(id), None);

    assert!(app
        .manager
        .update_connection(id, to(moved.base_url(), None))
        .await
        .is_err());
    app.manager
        .update_connection(id, to(server.base_url(), Some(PASSWORD)))
        .await
        .unwrap();
    assert_eq!(app.manager.edit_problem(id), None);
}

#[tokio::test]
async fn a_changed_password_stops_at_wrong_password() {
    let state = behaviour("Jellyfin Server", "10.10.0");
    let server = serve(&state).await;
    let app = app();
    let id = add(&app, &server.base_url()).await;
    list(&app, id, "").await;
    {
        let mut state = state.lock().unwrap();
        state.password = "changed".into();
        state.token += 1;
    }
    let error = app.manager.folder_entries(id, "films", None).await;
    assert_eq!(error.unwrap_err(), SourceError::WrongPassword);
}

/// A server locks an account after a few wrong passwords: unlike a share, it
/// is not tried again by itself after ten minutes and an hour.
#[tokio::test]
async fn a_changed_password_is_not_tried_again_by_itself() {
    let state = behaviour("Jellyfin Server", "10.10.0");
    let server = serve(&state).await;
    let clock = FakeClock::new(1_700_000_000);
    let app = app();
    let manager = SourceManager::new(
        Arc::clone(&app.db),
        app.secrets.clone(),
        Arc::new(PathLocalRoots),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
    );
    let connection = manager.connect(draft(&server.base_url())).await.unwrap();
    let all = [FolderSelection {
        path: String::new(),
        kind: FolderKind::Auto,
    }];
    let id = connection.save("Home", false, &all).await.unwrap().id;
    manager.folder_entries(id, "", None).await.unwrap();
    {
        let mut state = state.lock().unwrap();
        state.password = "changed".into();
        state.token += 1;
    }
    let error = manager.folder_entries(id, "films", None).await;
    assert_eq!(error.unwrap_err(), SourceError::WrongPassword);
    let tried = logins(&server);
    for seconds in [601, 3600, 7200] {
        // A refusal is remembered for two seconds of real time.
        tokio::time::sleep(Duration::from_millis(2100)).await;
        clock.advance(Duration::from_secs(seconds));
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert_eq!(logins(&server), tried);
}

#[tokio::test]
async fn a_refused_token_is_replaced_on_every_path() {
    let state = behaviour("Jellyfin Server", "10.10.0");
    let server = serve(&state).await;
    let app = app();
    let id = add(&app, &server.base_url()).await;
    list(&app, id, "").await;
    let expire = || {
        state.lock().unwrap().token += 1;
        logins(&server)
    };

    let before = expire();
    assert!(!list(&app, id, "films").await.is_empty());
    assert_eq!(logins(&server), before + 1, "listing");

    let film = "films/mv%2E1.v1.mkv";
    let before = expire();
    let file = app.manager.open_media(id, film).await.unwrap();
    assert_eq!(logins(&server), before + 1, "opening");

    let before = expire();
    let read = file.read_at(150_000, 4000).await.unwrap();
    assert_eq!(&read[..], &video()[150_000..154_000]);
    assert_eq!(logins(&server), before + 1, "reading while playing");

    let before = expire();
    let poster = app
        .manager
        .read_small(id, "films/mv%2E1.primary.jpg", 4096)
        .await
        .unwrap();
    assert_eq!(&poster[..], b"poster-bytes");
    assert_eq!(logins(&server), before + 1, "images");

    let media = app.manager.media_server(id).await.unwrap().unwrap();
    let before = expire();
    media
        .request(|api| async move { api.list_libraries().await })
        .await
        .unwrap();
    assert_eq!(logins(&server), before + 1, "library and progress calls");
}

#[tokio::test]
async fn a_dropped_connection_is_retried_while_playing() {
    let state = behaviour("Jellyfin Server", "10.10.0");
    let server = serve(&state).await;
    let app = app();
    let id = add(&app, &server.base_url()).await;
    let file = app
        .manager
        .open_media(id, "films/mv%2E1.v1.mkv")
        .await
        .unwrap();
    // One read reports a failure that can be retried; the read-ahead that
    // playback puts on top is what retries it.
    state.lock().unwrap().drop_streams = 1;
    let error = file.read_at(120_000, 4000).await.unwrap_err();
    assert!(error.is_transient());
    state.lock().unwrap().drop_streams = 1;
    let playing = ReadAheadBuffer::new(file, ReadAheadConfig::default());
    let read = playing.read_range(120_000, 4000).await.unwrap();
    assert_eq!(&read[..], &video()[120_000..124_000]);
    assert_eq!(state.lock().unwrap().drop_streams, 0, "one was dropped");
}

#[tokio::test]
async fn a_trusted_certificate_works_and_a_changed_one_is_told_apart() {
    let state = behaviour("Jellyfin Server", "10.10.0");
    let served = Arc::clone(&state);
    let server = TestServer::start_tls(Arc::new(move |request| {
        FakeReply::Response(answer(&served, request))
    }))
    .await;
    let app = app();
    let error = app.manager.connect(draft(&server.secure_url())).await;
    let Err(SourceError::CertificateUntrusted(presented)) = error else {
        panic!("expected an untrusted certificate");
    };

    let wrong = draft(&server.secure_url()).with_trusted_fingerprint("00".repeat(32));
    assert!(matches!(
        app.manager.connect(wrong).await,
        Err(SourceError::CertificateChanged { .. })
    ));

    let trusted = draft(&server.secure_url()).with_trusted_fingerprint(presented.sha256);
    let connection = app.manager.connect(trusted).await.unwrap();
    assert!(!connection.is_unencrypted());
    let id = connection.save("Home", false, &[]).await.unwrap().id;
    let file = app
        .manager
        .open_media(id, "films/mv%2E1.v1.mkv")
        .await
        .unwrap();
    let read = file.read_at(0, 100).await.unwrap();
    assert_eq!(&read[..], &video()[..100]);
}
