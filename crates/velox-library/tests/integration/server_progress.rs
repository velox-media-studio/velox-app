//! Playback state kept in step with a fake server. Every title is made up.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use velox_library::{Pull, ServerProgress};
use velox_model::library::SourceKind;
use velox_storage::{ServerProgressRow, VeloxDatabase};

use crate::common::memory_db;
use crate::fake_server::{FakeReply, FakeResponse, RecordedRequest};
use crate::media_server::{movie, show_items, App, State};

const MINUTE: u64 = 60_000;
const OLD: &str = "2001-01-01T00:00:00Z";
const LATER: &str = "2099-01-01T00:00:00Z";

/// What the fake server was asked about playback, and how it misbehaves.
#[derive(Default)]
pub(crate) struct Fake {
    /// Every request after the import, as `METHOD path`.
    log: Vec<String>,
    offline: bool,
    /// Drops the connection when an item is read after it was written.
    lose_read_back: bool,
    written: bool,
    /// Refuses the token once.
    expire: bool,
    refuse_reports: bool,
    /// Keeps no position, as for a film too short to resume.
    forget_positions: bool,
}

pub(crate) fn matches(item: &Value, filter: Option<&str>) -> bool {
    match filter {
        Some("IsPlayed") => item["UserData"]["Played"] == true,
        Some("IsResumable") => item["UserData"]["PlaybackPositionTicks"].as_u64() > Some(0),
        _ => true,
    }
}

pub(crate) fn answer(
    state: &mut State,
    request: &RecordedRequest,
    path: &str,
) -> Option<FakeReply> {
    let ok = |value| Some(FakeReply::Response(FakeResponse::json(200, value)));
    let empty = |status| Some(FakeReply::Response(FakeResponse::empty(status)));
    state
        .progress
        .log
        .push(format!("{} {path}", request.method));
    if state.progress.offline {
        return Some(FakeReply::Disconnect);
    }
    if state.progress.expire && path != "/Users/AuthenticateByName" && path.contains("Items") {
        state.progress.expire = false;
        return empty(401);
    }
    let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
    if path.starts_with("/Sessions/Playing") {
        if state.progress.refuse_reports {
            return empty(500);
        }
        if path.ends_with("Stopped") {
            let item = find(state, body["ItemId"].as_str()?)?;
            item["UserData"]["PlaybackPositionTicks"] = body["PositionTicks"].clone();
        }
        return empty(204);
    }
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let forget = state.progress.forget_positions;
    match (request.method.as_str(), parts.as_slice()) {
        ("GET", ["Items", id] | ["Users", _, "Items", id]) => {
            if state.progress.lose_read_back && state.progress.written {
                return Some(FakeReply::Disconnect);
            }
            match find(state, id) {
                Some(item) => ok(item.clone()),
                None => empty(404),
            }
        }
        ("POST", ["UserItems", id, "UserData"] | ["Users", _, "Items", id, "UserData"]) => {
            state.progress.written = true;
            let data = &mut find(state, id)?["UserData"];
            for key in ["Played", "LastPlayedDate", "PlaybackPositionTicks"] {
                if !body[key].is_null() {
                    data[key] = body[key].clone();
                }
            }
            if forget {
                data["PlaybackPositionTicks"] = json!(0);
            }
            empty(200)
        }
        (method, ["UserPlayedItems", id] | ["Users", _, "PlayedItems", id]) => {
            state.progress.written = true;
            find(state, id)?["UserData"] =
                json!({"Played": method == "POST", "PlaybackPositionTicks": 0});
            empty(200)
        }
        _ => None,
    }
}

fn find<'a>(state: &'a mut State, id: &str) -> Option<&'a mut Value> {
    state.items.iter_mut().find(|item| item["Id"] == id)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

struct Device {
    app: App,
    progress: Arc<ServerProgress>,
}

impl Device {
    async fn new(kind: SourceKind, db: Arc<VeloxDatabase>, items: Vec<Value>) -> Self {
        let app = App::add(kind, db, items).await;
        app.import(true).await;
        app.state.lock().unwrap().progress = Fake::default();
        let progress = ServerProgress::new(Arc::clone(&app.db));
        Self { app, progress }
    }

    async fn films(items: Vec<Value>) -> Self {
        Self::new(SourceKind::Jellyfin, memory_db(), items).await
    }

    async fn sync(&self, pull: Pull) {
        let _ = self
            .progress
            .sync_source(&self.app.manager, self.app.source, pull)
            .await;
    }

    fn rows(&self) -> Vec<ServerProgressRow> {
        self.app.db.server_progress(self.app.source).unwrap()
    }

    /// The file of an item's version.
    fn file(&self, item: &str, version: &str) -> u64 {
        let name = format!("{item}.{version}.");
        let rows = self.rows();
        let found = rows.iter().find(|row| row.locator.contains(&name));
        found.unwrap().file_id
    }

    fn local(&self, file: u64) -> Option<(u64, bool)> {
        let state = self.app.db.get_play_state(file).unwrap();
        state.map(|s| (s.position_ms, s.watched))
    }

    fn play(&self, file: u64, position_ms: u64, at: i64) {
        self.app
            .db
            .save_play_state(file, position_ms, 100 * MINUTE, false, at)
            .unwrap();
    }

    fn unsent(&self) -> bool {
        self.app.db.has_unsent_progress(self.app.source).unwrap()
    }

    fn there(&self, item: &str) -> (u64, bool) {
        let mut state = self.app.state.lock().unwrap();
        let data = &find(&mut state, item).unwrap()["UserData"];
        (
            data["PlaybackPositionTicks"].as_u64().unwrap_or(0) / 10_000,
            data["Played"] == true,
        )
    }

    fn set_there(&self, item: &str, data: Value) {
        find(&mut self.app.state.lock().unwrap(), item).unwrap()["UserData"] = data;
    }

    fn fake(&self, change: impl FnOnce(&mut Fake)) {
        change(&mut self.app.state.lock().unwrap().progress);
    }

    /// The requests so far, which are then forgotten.
    fn requests(&self) -> Vec<String> {
        std::mem::take(&mut self.app.state.lock().unwrap().progress.log)
    }
}

fn writes(requests: &[String]) -> Vec<&String> {
    requests.iter().filter(|r| !r.starts_with("GET")).collect()
}

fn film(id: &str) -> Value {
    movie(id, "Paper Lantern", 2020, None)
}

#[tokio::test(flavor = "multi_thread")]
async fn every_local_change_is_marked_and_importing_is_not_one() {
    let mut seen = film("m1");
    seen["UserData"] = json!({"Played": true});
    let device = Device::films(vec![seen]).await;
    let file = device.file("m1", "m1");
    assert!(!device.unsent(), "the import");
    assert_eq!(device.local(file), Some((0, true)));

    let db = &device.app.db;
    let sent = || async { device.sync(Pull::Never).await };
    let change = db.mark_file_watched(file, false).unwrap();
    assert!(device.unsent(), "unmarked");
    sent().await;
    assert!(!device.unsent());
    db.undo_watched_change(&change).unwrap();
    assert!(device.unsent(), "undone");
    sent().await;
    let movie = db.server_progress(device.app.source).unwrap()[0].file_id;
    db.save_playing_position(movie, MINUTE, 100 * MINUTE, now())
        .unwrap();
    assert!(device.unsent(), "a position while playing");
    sent().await;
    let path = device.rows()[0].locator.clone();
    db.mark_paths_watched(device.app.source, &[path], false)
        .unwrap();
    assert!(device.unsent(), "marked by path");
}

#[tokio::test(flavor = "multi_thread")]
async fn watched_offline_is_sent_later_and_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("velox-progress-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("library.db");
    let db = Arc::new(VeloxDatabase::open(&path).unwrap());
    for kind in [SourceKind::Jellyfin, SourceKind::Emby] {
        let db = match kind {
            SourceKind::Jellyfin => Arc::clone(&db),
            _ => memory_db(),
        };
        let device = Device::new(kind, db, vec![film("m1")]).await;
        let file = device.file("m1", "m1");
        device.fake(|fake| fake.offline = true);
        device.app.db.mark_file_watched(file, true).unwrap();
        device.sync(Pull::Never).await;
        assert!(device.unsent());
        if kind == SourceKind::Jellyfin {
            // The app quits and starts again.
            let reopened = VeloxDatabase::open(&path).unwrap();
            assert!(reopened.has_unsent_progress(device.app.source).unwrap());
        }
        device.fake(|fake| fake.offline = false);
        device.sync(Pull::Never).await;
        assert_eq!(device.there("m1"), (0, true), "{kind:?}");
        assert!(!device.unsent());
        device.requests();
        device.sync(Pull::Never).await;
        assert!(device.requests().is_empty());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn positions_are_written_to_both_servers() {
    for kind in [SourceKind::Jellyfin, SourceKind::Emby] {
        let device = Device::new(kind, memory_db(), vec![film("m1")]).await;
        let file = device.file("m1", "m1");
        device.play(file, 30 * MINUTE, now());
        device.sync(Pull::Never).await;
        assert_eq!(device.there("m1"), (30 * MINUTE, false), "{kind:?}");
        assert!(!device.unsent());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_connection_halfway_repeats_nothing_and_loses_nothing() {
    let device = Device::films(vec![film("m1")]).await;
    let file = device.file("m1", "m1");
    device.app.db.mark_file_watched(file, true).unwrap();
    device.fake(|fake| fake.lose_read_back = true);
    device.sync(Pull::Never).await;
    assert!(device.unsent(), "not read back");
    assert_eq!(writes(&device.requests()).len(), 1);
    device.fake(|fake| fake.lose_read_back = false);
    device.sync(Pull::Never).await;
    assert!(writes(&device.requests()).is_empty(), "sent once");
    assert!(!device.unsent());
    assert_eq!(device.local(file), Some((0, true)));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_changes_is_followed() {
    let device = Device::films(vec![film("m1")]).await;
    let file = device.file("m1", "m1");
    device.set_there("m1", json!({"Played": true, "LastPlayedDate": LATER}));
    device.sync(Pull::Now).await;
    assert_eq!(device.local(file), Some((0, true)), "watched there");
    assert!(!device.unsent(), "following is not a change made here");
    device.set_there("m1", json!({"PlaybackPositionTicks": 20 * MINUTE * 10_000}));
    device.sync(Pull::Now).await;
    assert_eq!(device.local(file), Some((20 * MINUTE, false)));
    device.set_there("m1", json!({"Played": false}));
    device.sync(Pull::Now).await;
    assert_eq!(device.local(file), None, "cleared there");
    assert!(!device.unsent());
}

#[tokio::test(flavor = "multi_thread")]
async fn when_both_changed_the_later_wins() {
    for (date, follows) in [(Some(LATER), true), (Some(OLD), false), (None, false)] {
        let device = Device::films(vec![film("m1")]).await;
        let file = device.file("m1", "m1");
        device.play(file, 30 * MINUTE, now());
        let mut there = json!({"PlaybackPositionTicks": 50 * MINUTE * 10_000});
        if let Some(date) = date {
            there["LastPlayedDate"] = json!(date);
        }
        device.set_there("m1", there);
        device.sync(Pull::Now).await;
        let position = if follows { 50 * MINUTE } else { 30 * MINUTE };
        assert_eq!(device.local(file), Some((position, false)), "{date:?}");
        assert_eq!(device.there("m1"), (position, false), "{date:?}");
        assert!(!device.unsent());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_keeps_differently_is_not_sent_again() {
    let device = Device::films(vec![film("m1")]).await;
    let file = device.file("m1", "m1");
    device.fake(|fake| fake.forget_positions = true);
    device.play(file, 30 * MINUTE, now());
    device.sync(Pull::IfDue).await;
    assert_eq!(device.there("m1"), (0, false));
    device.requests();
    for _ in 0..3 {
        device.sync(Pull::IfDue).await;
    }
    assert!(device.requests().is_empty());
    for _ in 0..3 {
        device.sync(Pull::Now).await;
    }
    assert!(writes(&device.requests()).is_empty());
    assert_eq!(device.local(file), Some((30 * MINUTE, false)), "kept here");
}

#[tokio::test(flavor = "multi_thread")]
async fn versions_share_the_one_state_the_server_keeps() {
    let mut two = film("m1");
    let mut other = two["MediaSources"][0].clone();
    other["Id"] = json!("m1b");
    two["MediaSources"].as_array_mut().unwrap().push(other);
    let device = Device::films(vec![two]).await;
    let (first, second) = (device.file("m1", "m1"), device.file("m1", "m1b"));

    // Nothing played yet: the first version takes the server's state.
    device.set_there("m1", json!({"PlaybackPositionTicks": 10 * MINUTE * 10_000}));
    device.sync(Pull::Now).await;
    assert_eq!(device.local(first), Some((10 * MINUTE, false)));
    assert_eq!(device.local(second), None);

    device.play(second, 40 * MINUTE, now() + 5);
    device.sync(Pull::Never).await;
    assert_eq!(
        device.there("m1"),
        (40 * MINUTE, false),
        "the one played last"
    );
    device.set_there("m1", json!({"PlaybackPositionTicks": 60 * MINUTE * 10_000}));
    device.sync(Pull::Now).await;
    assert_eq!(device.local(second), Some((60 * MINUTE, false)));
    assert_eq!(device.local(first), Some((10 * MINUTE, false)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_two_episodes_carries_both() {
    let mut items = show_items();
    items[2]["UserData"] = json!({});
    let device = Device::films(items).await;
    let file = device.file("e2", "e2");
    let db = &device.app.db;
    let show = db.list_library_files_for_source(device.app.source).unwrap();
    assert_eq!(show.len(), 2);
    db.mark_file_watched(file, true).unwrap();
    device.sync(Pull::Never).await;
    assert_eq!(device.there("e2"), (0, true));
    device.set_there("e2", json!({"Played": false}));
    device.sync(Pull::Now).await;
    assert_eq!(device.local(file), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn playback_is_reported_and_read_back() {
    let device = Device::films(vec![film("m1")]).await;
    let file = device.file("m1", "m1");
    let mut playing = device.progress.report(
        &tokio::runtime::Handle::current(),
        Arc::clone(&device.app.manager),
        device.app.source,
        file,
    );
    playing.at(MINUTE, false);
    playing.at(MINUTE + 100, false);
    playing.at(MINUTE + 100, true);
    playing.at(MINUTE + 100, false);
    playing.at(30 * MINUTE, false);
    device.play(file, 30 * MINUTE, now());
    tokio::time::sleep(Duration::from_millis(500)).await;
    let reports = device.requests();
    assert_eq!(
        reports,
        [
            "POST /Sessions/Playing",
            "POST /Sessions/Playing/Progress",
            "POST /Sessions/Playing/Progress",
            "POST /Sessions/Playing/Progress",
        ],
        "start, pause, resume, seek"
    );
    device.sync(Pull::Now).await;
    let during = device.requests();
    assert!(writes(&during).is_empty(), "left alone: {during:?}");
    assert!(device.unsent());

    drop(playing);
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(
        device.requests(),
        ["POST /Sessions/Playing/Stopped", "GET /Items/m1"]
    );
    assert!(!device.unsent());
    assert_eq!(device.rows()[0].seen.unwrap().position_ms, 30 * MINUTE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_report_leaves_the_change_marked() {
    let device = Device::films(vec![film("m1")]).await;
    let file = device.file("m1", "m1");
    device.fake(|fake| fake.refuse_reports = true);
    let mut playing = device.progress.report(
        &tokio::runtime::Handle::current(),
        Arc::clone(&device.app.manager),
        device.app.source,
        file,
    );
    playing.at(MINUTE, false);
    device.play(file, MINUTE, now());
    drop(playing);
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(device.unsent());
    device.sync(Pull::Never).await;
    assert_eq!(device.there("m1"), (MINUTE, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_token_is_replaced() {
    let device = Device::films(vec![film("m1")]).await;
    let file = device.file("m1", "m1");
    device.app.db.mark_file_watched(file, true).unwrap();
    device.fake(|fake| fake.expire = true);
    device.sync(Pull::Never).await;
    assert_eq!(device.there("m1"), (0, true));
    assert!(!device.unsent());
    let requests = device.requests();
    assert!(requests.iter().any(|r| r.ends_with("AuthenticateByName")));
}

#[tokio::test(flavor = "multi_thread")]
async fn ten_thousand_watched_films_pull_in_few_requests() {
    let items = (0..10_000)
        .map(|n| {
            let mut item = movie(&format!("m{n}"), &format!("Made up {n}"), 2020, None);
            item["UserData"] = json!({"Played": true});
            item
        })
        .collect();
    let device = Device::films(items).await;
    let started = Instant::now();
    device.sync(Pull::Now).await;
    let elapsed = started.elapsed();
    let requests = device.requests();
    println!("10000 watched: {} requests, {elapsed:?}", requests.len());
    // The libraries, ten pages of watched and one empty page of resumable.
    assert!(requests.len() <= 13, "{requests:?}");
    assert!(writes(&requests).is_empty());
}

/// Against a real server; see the design document. It changes the watch state
/// of one film, which has to be restored afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_real_server_and_the_library_agree() {
    let (Ok(address), Ok(user), Ok(password)) = (
        std::env::var("VELOX_JELLYFIN_URL"),
        std::env::var("VELOX_JELLYFIN_USER"),
        std::env::var("VELOX_JELLYFIN_PASSWORD"),
    ) else {
        return;
    };
    let db = memory_db();
    let manager = velox_sources::SourceManager::new_with_real_clock(
        Arc::clone(&db),
        velox_sources::MemorySecretStore::new(),
        Arc::new(velox_sources::PathLocalRoots),
        velox_sources::SourceManagerConfig::default(),
    );
    let draft = velox_sources::Draft::new(SourceKind::Jellyfin, address)
        .with_username(user)
        .with_password(password);
    let all = [velox_sources::FolderSelection {
        path: String::new(),
        kind: velox_model::library::FolderKind::Auto,
    }];
    let connection = manager.connect(draft).await.unwrap();
    let source = connection.save("Server", false, &all).await.unwrap().id;
    let server = manager.media_server(source).await.unwrap().unwrap();
    velox_library::LibraryPipeline::new(Arc::clone(&db), crate::common::pipeline_options())
        .run_server(
            source,
            server.clone(),
            "",
            true,
            tokio_util::sync::CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();

    // The longest film, so that the server keeps a position in it.
    let rows = db.server_progress(source).unwrap();
    let files = db.list_library_files_for_source(source).unwrap();
    let longest = files
        .iter()
        .max_by_key(|file| file.metadata.duration_ms)
        .unwrap();
    let row = rows.iter().find(|row| row.file_id == longest.id).unwrap();
    let (item, _) = velox_sources::media_server::video_ids(&row.locator).unwrap();
    let duration = longest.metadata.duration_ms.unwrap();
    assert!(duration >= 5 * MINUTE, "{duration}");
    let there = || async {
        let id = item.clone();
        let found = server
            .request(move |server| {
                let id = id.clone();
                async move { server.get_item(&id).await }
            })
            .await
            .unwrap();
        (found.user_data.playback_position_ms, found.user_data.played)
    };
    let progress = ServerProgress::new(Arc::clone(&db));

    // Reported playback.
    let mut playing = progress.report(
        &tokio::runtime::Handle::current(),
        Arc::clone(&manager),
        source,
        longest.id,
    );
    playing.at(duration / 3, false);
    playing.at(duration / 2, false);
    tokio::time::sleep(Duration::from_secs(1)).await;
    drop(playing);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(there().await, (duration / 2, false), "reported");

    // Marked on the server, followed here.
    let id = item.clone();
    server
        .request(move |server| {
            let id = id.clone();
            async move { server.set_played(&id, true).await }
        })
        .await
        .unwrap();
    progress
        .sync_source(&manager, source, Pull::Now)
        .await
        .unwrap();
    assert!(db.get_play_state(longest.id).unwrap().unwrap().watched);

    // Changed here while nothing was sent, then sent: unmarked, and a position.
    db.mark_file_watched(longest.id, false).unwrap();
    progress
        .sync_source(&manager, source, Pull::Never)
        .await
        .unwrap();
    assert_eq!(there().await, (0, false), "unmarked");
    db.save_play_state(longest.id, duration / 4, duration, false, now())
        .unwrap();
    progress
        .sync_source(&manager, source, Pull::Never)
        .await
        .unwrap();
    assert_eq!(there().await, (duration / 4, false), "position");
    assert!(!db.has_unsent_progress(source).unwrap());
    // And cleared there, cleared here.
    let id = item.clone();
    server
        .request(move |server| {
            let id = id.clone();
            async move { server.set_played(&id, false).await }
        })
        .await
        .unwrap();
    progress
        .sync_source(&manager, source, Pull::Now)
        .await
        .unwrap();
    assert!(db.get_play_state(longest.id).unwrap().is_none());
    manager.remove_source(source).await.unwrap();
}
