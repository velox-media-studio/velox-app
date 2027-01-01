//! The moments the app sends and reads progress by itself, against a fake
//! server.

use super::*;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use serde_json::{json, Value};
use velox_model::library::{FolderKind, SourceKind};
use velox_sources::{
    ConnectionUpdate, Draft, FolderSelection, MemorySecretStore, PathLocalRoots, Secret,
    SourceState, SourceStatusInfo,
};

use crate::scan::ScanState;

use crate::companions::fake_server::{FakeReply, FakeResponse, RecordedRequest, TestServer};

struct NoListener;

impl CoreListener for NoListener {
    fn on_library_changed(&self, _revision: u64) {}
    fn on_source_changed(&self, _status: SourceStatusInfo) {}
    fn on_scan_changed(&self, _state: ScanState) {}
}

#[derive(Default)]
struct Server {
    watched: bool,
    refuse_writes: bool,
    refused: usize,
    written: usize,
    /// Set once the password was changed on the server.
    new_password: bool,
    /// The tokens given out before no longer work.
    signed_out: bool,
    sign_ins: usize,
}

fn answer(server: &Mutex<Server>, lists: &AtomicUsize, request: &RecordedRequest) -> FakeReply {
    let ok = |value: Value| FakeReply::Response(FakeResponse::json(200, value));
    let empty = |status| FakeReply::Response(FakeResponse::empty(status));
    let mut server = server.lock().unwrap();
    let film = json!({
        "Id": "m1", "Name": "Paper Lantern", "Type": "Movie", "ProductionYear": 2020,
        "UserData": {"Played": server.watched, "PlaybackPositionTicks": 0},
        "MediaSources": [{"Id": "m1", "Container": "mkv", "Size": 1000}]
    });
    let path = request.path.as_str();
    let param = |name: &str| request.query_param(name);
    match path {
        "/System/Info/Public" => ok(json!({"ProductName": "Jellyfin Server",
            "Version": "10.10.0", "Id": "server-1", "ServerName": "Home"})),
        "/Users/AuthenticateByName" => {
            server.sign_ins += 1;
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let password = if server.new_password {
                "other"
            } else {
                "secret"
            };
            if body["Pw"] != password {
                return empty(401);
            }
            server.signed_out = false;
            ok(json!({"AccessToken": "token-1",
                "ServerId": "server-1", "User": {"Id": "u1", "Name": "viewer"}}))
        }
        _ if server.signed_out => empty(401),
        "/Users/Me" => ok(json!({"Id": "u1", "Name": "viewer"})),
        "/Items/m1" => ok(film),
        "/UserPlayedItems/m1" if server.refuse_writes => {
            server.refused += 1;
            empty(500)
        }
        "/UserPlayedItems/m1" => {
            server.watched = request.method == "POST";
            server.written += 1;
            empty(200)
        }
        _ if path.ends_with("Views") => ok(json!({"Items": [
            {"Id": "films", "Name": "Films", "CollectionType": "movies"}
        ]})),
        "/Items" => {
            let found = match param("filters") {
                Some("IsPlayed") => {
                    lists.fetch_add(1, Ordering::SeqCst);
                    server.watched
                }
                Some(_) => false,
                None => param("ids").is_some() || param("parentId") == Some("films"),
            };
            let films = if found && param("startIndex").is_none() {
                vec![film]
            } else {
                Vec::new()
            };
            ok(json!({"TotalRecordCount": films.len(), "Items": films}))
        }
        _ => empty(404),
    }
}

fn waits_for(what: &str, within: Duration, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < within, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn marking_returning_and_removing_reach_the_server() {
    let state = Arc::new(Mutex::new(Server::default()));
    let lists = Arc::new(AtomicUsize::new(0));
    let (seen, listed) = (Arc::clone(&state), Arc::clone(&lists));
    let server = TestServer::start(Arc::new(move |request| answer(&seen, &listed, request))).await;
    let dir = std::env::temp_dir().join(format!("velox-core-progress-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let core = VeloxCore::open_with(
        CoreConfig {
            database_path: dir.join("library.db").to_string_lossy().into_owned(),
            cache_dir: dir.join("cache").to_string_lossy().into_owned(),
            language: "en-US".into(),
            library_from_names: true,
        },
        MemorySecretStore::new(),
        Arc::new(PathLocalRoots),
        Box::new(NoListener),
        RESCAN_AFTER,
    )
    .await
    .unwrap();

    let draft = Draft::new(SourceKind::Jellyfin, server.base_url())
        .with_username("viewer")
        .with_password("secret");
    let connection = core.sources().start_connect(draft).result().await.unwrap();
    let everything = vec![FolderSelection {
        path: String::new(),
        kind: FolderKind::Auto,
    }];
    let source = connection
        .save("Server".into(), false, everything)
        .await
        .unwrap()
        .id;
    let file = || {
        core.db
            .server_progress(source)
            .unwrap()
            .first()
            .map(|row| row.file_id)
    };
    let watched = || {
        let state = core.db.get_play_state(file().unwrap()).unwrap();
        state.is_some_and(|state| state.watched)
    };
    waits_for("the scan and its reading", Duration::from_secs(20), || {
        file().is_some() && lists.load(Ordering::SeqCst) > 0
    });
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Marked here.
    let started = Instant::now();
    core.db.mark_file_watched(file().unwrap(), true).unwrap();
    waits_for("the mark", Duration::from_secs(2), || {
        state.lock().unwrap().watched
    });
    println!("mark received after {:?}", started.elapsed());

    // Unmarked on the server while the app was away.
    tokio::time::sleep(Duration::from_millis(500)).await;
    state.lock().unwrap().watched = false;
    // Just read: coming back does not read again.
    let read = lists.load(Ordering::SeqCst);
    core.set_foreground(false);
    core.set_foreground(true);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(lists.load(Ordering::SeqCst), read);
    // A minute later a scan or a source coming online still does not.
    core.server_progress.age_pull_times(Duration::from_secs(61));
    core.sync_server(source, Pull::IfDue);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(lists.load(Ordering::SeqCst), read);
    core.set_foreground(false);
    core.set_foreground(true);
    waits_for("the reading", Duration::from_secs(5), || !watched());

    // Not yet sent when the source is removed.
    state.lock().unwrap().refuse_writes = true;
    core.db.mark_file_watched(file().unwrap(), true).unwrap();
    waits_for("the refused send", Duration::from_secs(5), || {
        state.lock().unwrap().refused > 0
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    state.lock().unwrap().refuse_writes = false;
    assert!(!state.lock().unwrap().watched);
    core.sources().remove(source).await.unwrap();
    assert!(state.lock().unwrap().watched, "sent before removing");

    core.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_password_is_remembered_after_a_restart() {
    let state = Arc::new(Mutex::new(Server::default()));
    let lists = Arc::new(AtomicUsize::new(0));
    let (seen, listed) = (Arc::clone(&state), Arc::clone(&lists));
    let server = TestServer::start(Arc::new(move |request| answer(&seen, &listed, request))).await;
    let dir = std::env::temp_dir().join(format!("velox-core-refused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let secrets = MemorySecretStore::new();
    let open = || {
        VeloxCore::open_with(
            CoreConfig {
                database_path: dir.join("library.db").to_string_lossy().into_owned(),
                cache_dir: dir.join("cache").to_string_lossy().into_owned(),
                language: "en-US".into(),
                library_from_names: true,
            },
            secrets.clone(),
            Arc::new(PathLocalRoots),
            Box::new(NoListener),
            RESCAN_AFTER,
        )
    };
    let core = open().await.unwrap();
    let draft = Draft::new(SourceKind::Jellyfin, server.base_url())
        .with_username("viewer")
        .with_password("secret");
    let connection = core.sources().start_connect(draft).result().await.unwrap();
    let everything = vec![FolderSelection {
        path: String::new(),
        kind: FolderKind::Auto,
    }];
    let source = connection
        .save("Server".into(), false, everything)
        .await
        .unwrap()
        .id;
    waits_for("the scan and its reading", Duration::from_secs(20), || {
        lists.load(Ordering::SeqCst) > 0
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sign_ins = || state.lock().unwrap().sign_ins;
    let wrong = |core: &Arc<VeloxCore>| core.manager.sign_in_rejected(source);

    let before = sign_ins();
    {
        let mut state = state.lock().unwrap();
        state.new_password = true;
        state.signed_out = true;
    }
    core.server_progress.forget_pull_times();
    core.set_foreground(false);
    core.set_foreground(true);
    waits_for("the refusal", Duration::from_secs(5), || wrong(&core));
    assert_eq!(sign_ins(), before + 1);
    core.shutdown();
    drop(core);

    let core = open().await.unwrap();
    waits_for("the status", Duration::from_secs(5), || wrong(&core));
    let status = core.manager.source_status(source).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::WrongPassword);
    assert_eq!(sign_ins(), before + 1, "no sign-in after the restart");

    // The user asks: one try, and the same answer.
    let _ = core.manager.reconnect(source).await;
    assert_eq!(sign_ins(), before + 2);
    assert!(wrong(&core));

    let update = ConnectionUpdate {
        password: Some(Secret::new("other".to_string())),
        ..Default::default()
    };
    core.manager
        .update_connection(source, update)
        .await
        .unwrap();
    assert_eq!(sign_ins(), before + 3);
    // Progress is read again.
    let read = lists.load(Ordering::SeqCst);
    core.server_progress.forget_pull_times();
    core.set_foreground(false);
    core.set_foreground(true);
    waits_for("the reading", Duration::from_secs(5), || {
        lists.load(Ordering::SeqCst) > read
    });
    assert!(!wrong(&core));

    core.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
