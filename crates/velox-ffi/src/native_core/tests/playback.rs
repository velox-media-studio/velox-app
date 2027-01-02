//! Playing a file of a source: what the player receives, cancelling, folder
//! grants, errors and saved progress.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::AtomicBool;

use tokio::task::{block_in_place, JoinHandle};

use super::images::{png, ranged};
use super::*;
use crate::library::FfiPlayState;
use crate::{
    default_player_config, FfiMpvBridge, FfiPlayerEvent, FfiPlayerListener, FfiPlayerPlatform,
    FfiPlayerSession, FfiPlayerState, FfiPropertyFormat, FfiPropertyValue, FfiStartAt,
    VeloxFfiError,
};

/// A player that records what it is told to load.
#[derive(Clone, Default)]
pub(super) struct Player {
    /// Makes the player refuse the next loads.
    pub(super) refuse: Arc<AtomicBool>,
    /// What the player says when asked whether it reached the end. A load
    /// clears it.
    pub(super) ended: Arc<AtomicBool>,
    loads: Arc<Mutex<Vec<Vec<String>>>>,
    commands: Arc<Mutex<Vec<Vec<String>>>>,
    open_ids: Arc<Mutex<Vec<u64>>>,
}

impl Player {
    /// How many states the listener has been sent.
    pub(super) fn pushes(&self) -> usize {
        self.open_ids.lock().unwrap().len()
    }

    pub(super) fn urls(&self) -> Vec<String> {
        let loads = self.loads.lock().unwrap();
        loads.iter().map(|args| args[1].clone()).collect()
    }

    pub(super) fn last_options(&self) -> String {
        let loads = self.loads.lock().unwrap();
        loads.last().expect("a load")[4].clone()
    }
}

impl FfiMpvBridge for Player {
    fn set_option(&self, _: String, _: String) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_string(&self, _: String, _: String) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_bool(&self, _: String, _: bool) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_double(&self, _: String, _: f64) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn command(&self, args: Vec<String>) -> Result<(), VeloxFfiError> {
        self.commands.lock().unwrap().push(args);
        Ok(())
    }
    fn initialize(&self) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn observe_property(&self, _: String, _: FfiPropertyFormat) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn load_file(&self, args: Vec<String>) -> Result<i64, VeloxFfiError> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(VeloxFfiError::InvalidState {
                reason: "refused".into(),
            });
        }
        let mut loads = self.loads.lock().unwrap();
        loads.push(args);
        self.ended.store(false, Ordering::SeqCst);
        Ok(loads.len() as i64)
    }
    fn get_property_string(&self, name: String) -> Result<Option<String>, VeloxFfiError> {
        if name == "eof-reached" && self.ended.load(Ordering::SeqCst) {
            return Ok(Some("yes".into()));
        }
        Ok((name == "time-pos").then(|| "120.000".into()))
    }
}

impl FfiPlayerListener for Player {
    fn on_state_changed(&self, state: FfiPlayerState) {
        self.open_ids.lock().unwrap().push(state.open_id);
    }
    fn on_position_changed(&self, _: u64, _: Option<u64>, _: u64) {}
}

/// A session over the core's library.
#[derive(Clone)]
pub(super) struct Screen {
    core: Arc<FfiCore>,
    pub(super) session: Arc<FfiPlayerSession>,
    pub(super) player: Player,
}

impl Screen {
    pub(super) fn new(app: &App, core: &Arc<FfiCore>) -> Self {
        let player = Player::default();
        let session = block_in_place(|| {
            FfiPlayerSession::with_library(
                default_player_config(FfiPlayerPlatform::Ios),
                Box::new(player.clone()),
                Box::new(player.clone()),
                app.dir.join("subtitles").to_string_lossy().into(),
                core.library(),
            )
        })
        .expect("session");
        Self {
            core: Arc::clone(core),
            session,
            player,
        }
    }

    pub(super) async fn play(&self, source_id: u64, path: &str) -> Result<u64, FfiSourceError> {
        self.session
            .open_source_file(
                Arc::clone(&self.core),
                source_id,
                path.into(),
                None,
                None,
                FfiStartAt::Resume,
                false,
            )
            .await
    }

    pub(super) fn start(
        &self,
        source_id: u64,
        path: &str,
    ) -> JoinHandle<Result<u64, FfiSourceError>> {
        let (screen, path) = (self.clone(), path.to_string());
        tokio::spawn(async move { screen.play(source_id, &path).await })
    }

    /// Reports the last load as playing at two minutes and saves that.
    fn watch_two_minutes(&self) {
        let entry_id = self.player.loads.lock().unwrap().len() as i64;
        block_in_place(|| {
            let session = &self.session;
            session
                .on_event(FfiPlayerEvent::StartFile { entry_id })
                .unwrap();
            session.on_event(FfiPlayerEvent::FileLoaded).unwrap();
            session.on_event(FfiPlayerEvent::PlaybackRestart).unwrap();
            let report = |name: &str, value: f64| {
                session
                    .on_property_changed(name.into(), FfiPropertyValue::Double(value))
                    .unwrap();
            };
            report("duration", 600.0);
            // The position counts once the player has answered for it.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while session.state().position_ms != 121_000 {
                assert!(std::time::Instant::now() < deadline, "no position");
                report("time-pos", 121.0);
                std::thread::sleep(Duration::from_millis(1));
            }
            report("time-pos", 120.0);
            session.flush().unwrap();
        });
    }

    pub(super) fn stop(&self) {
        block_in_place(|| self.session.stop()).expect("stop");
    }

    pub(super) fn shutdown(&self) {
        block_in_place(|| self.session.shutdown()).expect("shutdown");
    }
}

pub(super) const PHONE: &str = "documents:";

async fn add(core: &FfiCore, draft: FfiSourceDraft, folders: &[&str]) -> u64 {
    let connection = core.sources().start_connect(draft).result().await.unwrap();
    let selections = folders
        .iter()
        .map(|path| FfiFolderSelection {
            path: (*path).into(),
            kind: crate::library::FfiFolderKind::Movie,
        })
        .collect();
    connection
        .save("Source".into(), false, selections)
        .await
        .unwrap()
        .id
}

pub(super) async fn add_phone(app: &App, core: &FfiCore, files: &[&str]) -> u64 {
    app.local_folder(PHONE, "phone", files);
    add(core, draft(FfiSourceKind::Local, PHONE), &[]).await
}

/// The newest grant the app handed out.
fn newest_grant(app: &App) -> String {
    format!("{PHONE}{}", app.roots.granted.load(Ordering::SeqCst) - 1)
}

fn times_returned(app: &App, grant: &str) -> usize {
    let returned = app.roots.returned.lock().unwrap();
    returned.iter().filter(|token| *token == grant).count()
}

/// Size of the files the server offers.
const SIZE: usize = 100_000;

fn bytes_of_a_file() -> Vec<u8> {
    (0..SIZE).map(|i| (i * 7 % 251) as u8).collect()
}

/// A WebDAV server with `Clips/a.mkv` and `Clips/b.mkv`. While `hold_a` is set
/// it does not answer requests for the content of `a.mkv`.
pub(super) struct Clips {
    server: webdav::TestServer,
    password: Arc<Mutex<String>>,
    pub(super) hold_a: Arc<AtomicBool>,
    pub(super) held: Arc<AtomicUsize>,
    /// While set, requests for a picture stay unanswered and are counted.
    pub(super) hold_pictures: Arc<AtomicBool>,
    pub(super) pictures_held: Arc<AtomicUsize>,
}

impl Clips {
    pub(super) async fn start() -> Self {
        Self::serving(bytes_of_a_file()).await
    }

    /// Both files hold `content`.
    pub(super) async fn serving(content: Vec<u8>) -> Self {
        let password = Arc::new(Mutex::new("first".to_string()));
        let hold_a = Arc::new(AtomicBool::new(false));
        let held = Arc::new(AtomicUsize::new(0));
        let (expected, hold, waiting) = (password.clone(), hold_a.clone(), held.clone());
        let hold_pictures = Arc::new(AtomicBool::new(false));
        let pictures_held = Arc::new(AtomicUsize::new(0));
        let (pictures, waiting_pictures) = (hold_pictures.clone(), pictures_held.clone());
        let server = webdav::start_plain(Arc::new(move |request: webdav::RawRequest| {
            let login = base64::engine::general_purpose::STANDARD
                .encode(format!("viewer:{}", expected.lock().unwrap()));
            if request.header("authorization") != Some(format!("Basic {login}").as_str()) {
                return webdav::TestResponse::Response {
                    status: 401,
                    headers: vec![("WWW-Authenticate".into(), "Basic realm=\"t\"".into())],
                    body: Vec::new(),
                };
            }
            if request.method == "PROPFIND" {
                return clips_listing(&request, content.len());
            }
            if request.path().ends_with(".png") {
                waiting_pictures.fetch_add(1, Ordering::SeqCst);
                block_in_place(|| {
                    while pictures.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                });
                waiting_pictures.fetch_sub(1, Ordering::SeqCst);
                return ranged(&request, png(100, content.len()));
            }
            if request.path() == "/dav/Clips/a.mkv" && hold.load(Ordering::SeqCst) {
                waiting.fetch_add(1, Ordering::SeqCst);
                block_in_place(|| {
                    while hold.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                });
            }
            clip_content(&request, &content)
        }))
        .await;
        Self {
            server,
            password,
            hold_a,
            held,
            hold_pictures,
            pictures_held,
        }
    }

    pub(super) async fn add_to(&self, core: &FfiCore) -> u64 {
        let draft = FfiSourceDraft {
            username: Some("viewer".into()),
            password: Some("first".into()),
            ..draft(
                FfiSourceKind::Webdav,
                &format!("http://{}/dav/", self.server.addr),
            )
        };
        add(core, draft, &[]).await
    }
}

fn clips_listing(request: &webdav::RawRequest, size: usize) -> webdav::TestResponse {
    let path = request.path().trim_end_matches('/');
    let folder = |href: &str| {
        (
            href.to_string(),
            "<d:resourcetype><d:collection/></d:resourcetype>".to_string(),
        )
    };
    let file = |href: &str| {
        let kind = format!("<d:resourcetype/><d:getcontentlength>{size}</d:getcontentlength>");
        (href.to_string(), kind)
    };
    let deep = request.header("depth") != Some("0");
    let items = match path {
        "/dav" => {
            let mut items = vec![folder("/dav/")];
            items.extend(deep.then(|| folder("/dav/Clips/")));
            items
        }
        "/dav/Clips" => {
            let mut items = vec![folder("/dav/Clips/")];
            if deep {
                items.extend([file("/dav/Clips/a.mkv"), file("/dav/Clips/b.mkv")]);
            }
            items
        }
        "/dav/Clips/a.mkv" | "/dav/Clips/b.mkv" => vec![file(path)],
        _ if path.ends_with(".png") => vec![file(path)],
        _ => return webdav::TestResponse::empty(404),
    };
    let body: String = items
        .iter()
        .map(|(href, kind)| {
            format!(
                "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{kind}</d:prop>\
                 <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
            )
        })
        .collect();
    webdav::TestResponse::status(
        207,
        &format!("<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">{body}</d:multistatus>"),
    )
}

fn clip_content(request: &webdav::RawRequest, content: &[u8]) -> webdav::TestResponse {
    if !matches!(request.path(), "/dav/Clips/a.mkv" | "/dav/Clips/b.mkv") {
        return webdav::TestResponse::empty(404);
    }
    let (body, size) = (content.to_vec(), content.len());
    let range = request
        .header("range")
        .and_then(|value| value.strip_prefix("bytes="));
    let Some((from, to)) = range.and_then(|range| range.split_once('-')) else {
        return webdav::TestResponse::Response {
            status: 200,
            headers: Vec::new(),
            body,
        };
    };
    let from: usize = from.parse().unwrap_or(0);
    let to = to.parse::<usize>().map_or(size - 1, |to| to.min(size - 1));
    webdav::TestResponse::Response {
        status: 206,
        headers: vec![("Content-Range".into(), format!("bytes {from}-{to}/{size}"))],
        body: body[from..=to].to_vec(),
    }
}

/// One GET against the local proxy.
fn fetch(url: &str, range: Option<&str>) -> (u16, Vec<u8>) {
    let (host, path) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    block_in_place(|| {
        let mut stream = std::net::TcpStream::connect(host).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let range = range.map_or(String::new(), |range| format!("Range: {range}\r\n"));
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{range}\r\n"
        )
        .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let status = line.split(' ').nth(1).unwrap().parse().unwrap();
        let mut length = 0;
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let header = line.trim().to_ascii_lowercase();
            if header.is_empty() {
                break;
            }
            if let Some(value) = header.strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        (status, body)
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_file_is_read_directly_and_holds_its_grant_while_current() {
    let app = App::new();
    let core = app.open().await;
    let source = add_phone(&app, &core, &["Clips/a.mkv", "Clips/b.mkv"]).await;
    let folder = app.dir.join("phone/Clips");
    std::fs::write(
        folder.join("a.srt"),
        "1\n00:00:01,000 --> 00:00:02,000\nHello\n",
    )
    .unwrap();
    let screen = Screen::new(&app, &core);

    let first = screen.play(source, "Clips/a.mkv").await.unwrap();
    assert_eq!(
        screen.player.urls(),
        [folder.join("a.mkv").to_string_lossy()]
    );
    let grant_a = newest_grant(&app);
    screen.watch_two_minutes();
    let subtitle = folder.join("a.srt").to_string_lossy().into_owned();
    until("companion subtitle", || {
        let commands = screen.player.commands.lock().unwrap();
        commands
            .iter()
            .any(|args| args[0] == "sub-add" && args[1] == subtitle)
    })
    .await;
    assert_eq!(times_returned(&app, &grant_a), 0);

    // Other media takes over.
    let second = screen.play(source, "Clips/b.mkv").await.unwrap();
    assert_eq!(second, first + 1);
    until("state of the second open", || {
        screen.player.open_ids.lock().unwrap().contains(&second)
    })
    .await;
    assert_eq!(times_returned(&app, &grant_a), 1);

    // Removing the source or leaving the app leaves the playing file alone.
    let grant_b = newest_grant(&app);
    core.sources().remove(source).await.unwrap();
    core.set_foreground(false);
    assert_eq!(times_returned(&app, &grant_b), 0);
    screen.stop();
    assert_eq!(times_returned(&app, &grant_b), 1);
    screen.stop();
    assert_eq!(times_returned(&app, &grant_b), 1);

    core.set_foreground(true);
    let source = add(&core, draft(FfiSourceKind::Local, PHONE), &[]).await;
    screen.play(source, "Clips/a.mkv").await.unwrap();
    let grant_c = newest_grant(&app);
    assert_eq!(times_returned(&app, &grant_c), 0);
    screen.shutdown();
    screen.shutdown();
    assert_eq!(times_returned(&app, &grant_c), 1);
    for grant in [&grant_a, &grant_b, &grant_c] {
        assert_eq!(times_returned(&app, grant), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_file_streams_through_the_local_proxy() {
    let app = App::new();
    let clips = Clips::start().await;
    let core = app.open().await;
    let source = clips.add_to(&core).await;
    let screen = Screen::new(&app, &core);

    screen.play(source, "Clips/a.mkv").await.unwrap();
    let url = screen.player.urls().remove(0);
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let original = bytes_of_a_file();
    let (status, body) = fetch(&url, None);
    assert_eq!((status, body == original), (200, true));
    core.set_foreground(false);
    let (status, body) = fetch(&url, Some("bytes=5000-5999"));
    assert_eq!((status, body.as_slice()), (206, &original[5000..6000]));
    screen.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failures_give_their_reason_and_load_nothing() {
    let app = App::new();
    let clips = Clips::start().await;
    let core = app.open().await;
    let remote = clips.add_to(&core).await;
    let phone = add_phone(&app, &core, &["Clips/a.mkv", "Clips/locked.mkv"]).await;
    let screen = Screen::new(&app, &core);

    let missing = screen.play(remote, "Clips/none.mkv").await;
    assert_eq!(missing, Err(FfiSourceError::NotFound));
    for path in ["Clips/none.mkv", "Clips"] {
        let missing = screen.play(phone, path).await;
        assert_eq!(missing, Err(FfiSourceError::NotFound), "{path}");
    }
    for path in ["", "../a.mkv", "/Clips/a.mkv"] {
        let invalid = screen.play(phone, path).await;
        assert!(
            matches!(invalid, Err(FfiSourceError::InvalidAddress { .. })),
            "{path}: {invalid:?}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = app.dir.join("phone/Clips/locked.mkv");
        let none = std::fs::Permissions::from_mode(0o000);
        std::fs::set_permissions(&locked, none).unwrap();
        // The superuser can read it anyway.
        if std::fs::File::open(&locked).is_err() {
            let denied = screen.play(phone, "Clips/locked.mkv").await;
            assert_eq!(
                denied,
                Err(FfiSourceError::PermissionDenied { account: None })
            );
        }
    }

    std::fs::rename(app.dir.join("phone"), app.dir.join("unplugged")).unwrap();
    let unplugged = screen.play(phone, "Clips/a.mkv").await;
    assert_eq!(unplugged, Err(FfiSourceError::Offline));
    // Only the grant the source manager keeps for itself is still out.
    let granted = app.roots.granted.load(Ordering::SeqCst);
    assert_eq!(app.roots.released.load(Ordering::SeqCst) + 1, granted);

    *clips.password.lock().unwrap() = "changed".into();
    let refused = screen.play(remote, "Clips/a.mkv").await;
    assert_eq!(refused, Err(FfiSourceError::WrongPassword));

    core.sources().remove(phone).await.unwrap();
    let removed = screen.play(phone, "Clips/a.mkv").await;
    assert_eq!(removed, Err(FfiSourceError::SourceRemoved));
    assert!(screen.player.urls().is_empty());

    screen.shutdown();
    let closed = screen.play(remote, "Clips/a.mkv").await;
    assert_eq!(closed, Err(FfiSourceError::Closed));
    let other = Screen::new(&app, &core);
    core.shutdown();
    let closed = other.play(remote, "Clips/a.mkv").await;
    assert_eq!(closed, Err(FfiSourceError::Closed));
    assert!(other.player.urls().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unreachable_server_is_offline() {
    let app = App::new();
    let clips = Clips::start().await;
    let core = app.open().await;
    let source = clips.add_to(&core).await;
    let screen = Screen::new(&app, &core);
    drop(clips);

    let offline = screen.play(source, "Clips/a.mkv").await;
    assert_eq!(offline, Err(FfiSourceError::Offline));
    assert!(screen.player.urls().is_empty());
    screen.shutdown();
}

/// An abandoned open answers while what it was waiting for still says nothing.
async fn promptly<T>(open: JoinHandle<T>) -> Result<T, tokio::task::JoinError> {
    tokio::time::timeout(Duration::from_secs(20), open)
        .await
        .expect("the abandoned open to answer")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_later_operation_wins_over_a_slow_open() {
    for action in ["source", "local", "stop", "shutdown", "core"] {
        let app = App::new();
        let clips = Clips::start().await;
        let core = app.open().await;
        let source = clips.add_to(&core).await;
        let screen = Screen::new(&app, &core);

        clips.hold_a.store(true, Ordering::SeqCst);
        let slow = screen.start(source, "Clips/a.mkv");
        until("the slow request", || clips.held.load(Ordering::SeqCst) > 0).await;
        match action {
            "source" => {
                let id = screen.play(source, "Clips/b.mkv").await.unwrap();
                assert_eq!(id, 1, "a cancelled open takes no id");
            }
            "local" => {
                let path = app.dir.join("other.mkv").to_string_lossy().into_owned();
                block_in_place(|| {
                    screen
                        .session
                        .open_local(path, None, None, FfiStartAt::Beginning, false)
                })
                .unwrap();
            }
            "stop" => screen.stop(),
            "shutdown" => screen.shutdown(),
            _ => core.shutdown(),
        }
        // It fails while the server still says nothing.
        let result = promptly(slow).await.unwrap();
        clips.hold_a.store(false, Ordering::SeqCst);
        match action {
            "core" => assert_eq!(result, Err(FfiSourceError::Closed)),
            _ => assert_eq!(result, Err(FfiSourceError::Cancelled), "{action}"),
        }
        // `open_local` returns before the player is told to load.
        if action == "local" {
            until("the local load", || !screen.player.urls().is_empty()).await;
        }
        let urls = screen.player.urls();
        match action {
            "source" => assert!(urls.len() == 1 && urls[0].ends_with("b.mkv"), "{urls:?}"),
            "local" => assert!(
                urls.len() == 1 && urls[0].ends_with("other.mkv"),
                "{urls:?}"
            ),
            _ => assert!(urls.is_empty(), "{action}: {urls:?}"),
        }
        screen.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_abandoned_open_loads_nothing_and_returns_its_grant() {
    for action in ["stop", "shutdown", "drop"] {
        let app = App::new();
        let core = app.open().await;
        let source = add_phone(&app, &core, &["Clips/a.mkv"]).await;
        let screen = Screen::new(&app, &core);
        // The source manager has its own grant after this.
        screen.play(source, "Clips/a.mkv").await.unwrap();
        screen.stop();
        let loads = screen.player.urls().len();

        app.roots.hold.store(true, Ordering::SeqCst);
        let slow = screen.start(source, "Clips/a.mkv");
        until("the grant request", || {
            app.roots.held.load(Ordering::SeqCst) > 0
        })
        .await;
        match action {
            "stop" => screen.stop(),
            "shutdown" => screen.shutdown(),
            _ => slow.abort(),
        }
        let result = promptly(slow).await;
        // The number of the grant that is still being resolved.
        let late = format!("{PHONE}{}", app.roots.granted.load(Ordering::SeqCst));
        app.roots.hold.store(false, Ordering::SeqCst);
        match result {
            Ok(result) => assert_eq!(result, Err(FfiSourceError::Cancelled), "{action}"),
            Err(error) => assert!(error.is_cancelled()),
        }
        until("its return", || times_returned(&app, &late) == 1).await;
        assert_eq!(screen.player.urls().len(), loads, "{action}");
        screen.shutdown();
    }
}

async fn folder_entry(core: &FfiCore, source_id: u64, folder: &str, name: &str) -> FfiFolderEntry {
    let cursor = core
        .sources()
        .open_folder(source_id, folder.into(), by_name(), false);
    let snapshot = last_snapshot(&cursor).await;
    let entry = snapshot
        .entries
        .into_iter()
        .find(|entry| entry.name == name);
    entry.expect("the file in its folder")
}

fn position(progress: &Option<FfiPlayState>) -> Option<u64> {
    progress.as_ref().map(|state| state.position_ms)
}

fn recorded_facts(app: &App, path: &str) -> (u64, bool) {
    let db = rusqlite::Connection::open(app.dir.join("data/library.db")).unwrap();
    db.query_row(
        "SELECT size_bytes, modified_at_epoch_sec IS NOT NULL FROM files WHERE locator = ?1",
        [path],
        |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn progress_of_an_unscanned_file_survives_the_first_scan() {
    let app = App::new();
    let core = app.open().await;
    app.local_folder(PHONE, "phone", &["Movies/seen.mkv"]);
    let source = add(&core, draft(FfiSourceKind::Local, PHONE), &["Movies"]).await;
    until("first scan", || app.events.finished_scans() >= 1).await;
    assert_eq!(library_total(&core).await, 1);
    video(&app.dir.join("phone/Movies/new.mkv"));
    let screen = Screen::new(&app, &core);

    screen.play(source, "Movies/new.mkv").await.unwrap();
    assert_eq!(
        screen.player.last_options(),
        "video-crop=,hr-seek-demuxer-offset=0,pause=no"
    );
    screen.watch_two_minutes();
    screen.stop();
    assert_eq!(
        recorded_facts(&app, "Movies/new.mkv"),
        (4 * 1024 * 1024, true)
    );
    assert_eq!(library_total(&core).await, 1);
    let listed = folder_entry(&core, source, "Movies", "new.mkv").await;
    assert_eq!(position(&listed.progress), Some(120_000));
    let file_id = listed.file_id.expect("a record");

    screen.play(source, "Movies/new.mkv").await.unwrap();
    assert_eq!(
        screen.player.last_options(),
        "start=120.000,video-crop=,hr-seek-demuxer-offset=0,pause=no"
    );
    screen.stop();

    core.start_scan(source, None).unwrap();
    until("second scan", || app.events.finished_scans() >= 2).await;
    assert_eq!(library_total(&core).await, 2);
    let scanned = folder_entry(&core, source, "Movies", "new.mkv").await;
    assert_eq!(scanned.file_id, Some(file_id));
    assert_eq!(position(&scanned.progress), Some(120_000));
    screen.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_progress_is_kept_for_next_time() {
    let app = App::new();
    let clips = Clips::start().await;
    let core = app.open().await;
    let source = clips.add_to(&core).await;
    let screen = Screen::new(&app, &core);

    screen.play(source, "Clips/a.mkv").await.unwrap();
    screen.watch_two_minutes();
    screen.stop();
    assert_eq!(recorded_facts(&app, "Clips/a.mkv").0, SIZE as u64);
    assert_eq!(library_total(&core).await, 0);
    let listed = folder_entry(&core, source, "Clips", "a.mkv").await;
    assert_eq!(position(&listed.progress), Some(120_000));

    screen.play(source, "Clips/a.mkv").await.unwrap();
    assert_eq!(
        screen.player.last_options(),
        "start=120.000,video-crop=,hr-seek-demuxer-offset=0,cache-pause-initial=yes,pause=no"
    );
    screen.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_cannot_be_recorded_still_plays() {
    let app = App::new();
    let core = app.open().await;
    let source = add_phone(&app, &core, &["Clips/a.mkv"]).await;
    rusqlite::Connection::open(app.dir.join("data/library.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_files BEFORE INSERT ON files
             BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
    let screen = Screen::new(&app, &core);

    screen.play(source, "Clips/a.mkv").await.unwrap();
    assert_eq!(screen.player.urls().len(), 1);
    screen.watch_two_minutes();
    let listed = folder_entry(&core, source, "Clips", "a.mkv").await;
    assert_eq!((listed.file_id, position(&listed.progress)), (None, None));
    screen.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_opens_alone_and_the_list_grows_to_its_folder() {
    let app = App::new();
    let clips = Clips::serving(bytes_of_a_file()).await;
    let core = app.open().await;
    let source = clips.add_to(&core).await;
    let screen = Screen::new(&app, &core);

    let target = crate::native_core::FfiPlayTarget::File {
        source_id: source,
        path: "Clips/a.mkv".into(),
        file_id: None,
    };
    let open_id = screen
        .session
        .play_target(Arc::clone(&core), target, FfiStartAt::Resume, false)
        .await
        .unwrap();
    until("the whole folder in the list", || {
        screen.session.state().queue.is_some_and(|q| q.total == 2)
    })
    .await;

    let contents = screen
        .session
        .queue_contents(Arc::clone(&core))
        .await
        .unwrap();
    assert_eq!(contents.open_id, open_id);
    let paths: Vec<_> = contents.items.iter().map(|i| i.path.clone()).collect();
    assert_eq!(
        paths,
        vec![Some("Clips/a.mkv".into()), Some("Clips/b.mkv".into())]
    );
    assert!(contents.items[0].file_id.is_some());
    // Growing the list did not load the playing file again.
    assert_eq!(screen.player.urls().len(), 1);

    block_in_place(|| screen.session.next()).unwrap();
    until("the next file loaded", || screen.player.urls().len() == 2).await;
    let queue = screen.session.state().queue.expect("queue");
    assert_eq!(queue.index, Some(1));
    assert!(!queue.has_next);
}
