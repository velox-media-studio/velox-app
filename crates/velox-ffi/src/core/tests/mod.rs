//! Shared fixtures: an in-memory credential store, local roots backed by
//! temporary folders, a recording listener and a small WebDAV server.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;

use super::cursor::FfiFolderCursor;
use super::*;
use crate::library::{FfiLibraryFilter, FfiLibraryQuery, FfiSourceKind};

#[path = "../../../../velox-sources/tests/common/webdav.rs"]
mod webdav;

#[allow(dead_code)]
#[path = "../../../../velox-session/tests/support/real_mpv.rs"]
mod mpv;

mod behaviour;
mod flow;
mod images;
#[cfg(unix)]
mod journey;
mod matching;
mod media_info;
mod playback;
mod playing;
mod queue;
mod real_playback;
mod session_progress;
mod sync;
mod wall;

// `webdav.rs` expects this from the module that includes it.
use self::until as wait_until;

#[derive(Clone, Default)]
struct Secrets {
    values: Arc<Mutex<HashMap<String, String>>>,
    /// Makes `save` panic, like a callback throwing something unexpected.
    broken: Arc<AtomicBool>,
}

impl FfiSecretStore for Secrets {
    fn load(&self, reference: String) -> Result<Option<String>, FfiSecretStoreError> {
        Ok(self.values.lock().unwrap().get(&reference).cloned())
    }
    fn save(&self, reference: String, secret: String) -> Result<(), FfiSecretStoreError> {
        assert!(!self.broken.load(Ordering::SeqCst), "broken store");
        self.values.lock().unwrap().insert(reference, secret);
        Ok(())
    }
    fn delete(&self, reference: String) -> Result<(), FfiSecretStoreError> {
        self.values.lock().unwrap().remove(&reference);
        Ok(())
    }
    fn list(&self) -> Result<Vec<String>, FfiSecretStoreError> {
        Ok(self.values.lock().unwrap().keys().cloned().collect())
    }
}

#[derive(Clone, Default)]
struct Roots {
    folders: Arc<Mutex<HashMap<String, PathBuf>>>,
    granted: Arc<AtomicUsize>,
    released: Arc<AtomicUsize>,
    broken: Arc<AtomicBool>,
    /// Every returned token, in order.
    returned: Arc<Mutex<Vec<String>>>,
    /// While set, `resolve` does not answer.
    hold: Arc<AtomicBool>,
    held: Arc<AtomicUsize>,
}

impl FfiLocalRoots for Roots {
    fn resolve(&self, address: String) -> Result<FfiLocalRoot, FfiLocalRootError> {
        assert!(!self.broken.load(Ordering::SeqCst), "broken roots");
        let folder = self
            .folders
            .lock()
            .unwrap()
            .get(&address)
            .cloned()
            .ok_or(FfiLocalRootError::NotFound)?;
        if self.hold.load(Ordering::SeqCst) {
            self.held.fetch_add(1, Ordering::SeqCst);
            while self.hold.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let grant = self.granted.fetch_add(1, Ordering::SeqCst);
        Ok(FfiLocalRoot {
            token: format!("{address}{grant}"),
            path: folder.to_string_lossy().into_owned(),
        })
    }
    fn release(&self, token: String) {
        self.returned.lock().unwrap().push(token);
        self.released.fetch_add(1, Ordering::SeqCst);
    }
}

type Hook = Box<dyn Fn(&Seen) + Send>;

#[derive(Debug, Clone)]
enum Seen {
    Library,
    Source(FfiSourceStatus),
    Scan(FfiScanState),
}

#[derive(Clone, Default)]
struct Recorder {
    seen: Arc<Mutex<Vec<Seen>>>,
    hook: Arc<Mutex<Option<Hook>>>,
}

impl Recorder {
    fn record(&self, event: Seen) {
        self.seen.lock().unwrap().push(event.clone());
        // Taken out while it runs, so a panicking hook poisons nothing.
        let hook = self.hook.lock().unwrap().take();
        if let Some(hook) = hook {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hook(&event)));
            // Unless the test installed another one in the meantime.
            self.hook.lock().unwrap().get_or_insert(hook);
            if let Err(payload) = result {
                std::panic::resume_unwind(payload);
            }
        }
    }

    fn scans(&self) -> Vec<FfiScanPhase> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                Seen::Scan(state) => Some(state.phase.clone()),
                _ => None,
            })
            .collect()
    }

    fn finished_scans(&self) -> usize {
        self.scans().iter().filter(|phase| phase.is_final()).count()
    }

    fn saw_state(&self, wanted: &FfiSourceState) -> bool {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Seen::Source(status) if status.state == *wanted))
    }

    fn library_changes(&self) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|event| matches!(event, Seen::Library))
            .count()
    }
}

impl FfiCoreListener for Recorder {
    fn on_library_changed(&self, _revision: u64) {
        self.record(Seen::Library);
    }
    fn on_source_changed(&self, status: FfiSourceStatus) {
        self.record(Seen::Source(status));
    }
    fn on_scan_changed(&self, state: FfiScanState) {
        self.record(Seen::Scan(state));
    }
}

/// Waits on a condition. The limit only stops a broken test from hanging.
async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..24_000 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened: {what}");
}

struct App {
    dir: PathBuf,
    secrets: Secrets,
    roots: Roots,
    events: Recorder,
}

impl App {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "velox-core-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            dir,
            secrets: Secrets::default(),
            roots: Roots::default(),
            events: Recorder::default(),
        }
    }

    fn config(&self) -> FfiCoreConfig {
        FfiCoreConfig {
            database_path: self.dir.join("data/library.db").to_string_lossy().into(),
            cache_dir: self.dir.join("cache").to_string_lossy().into(),
            language: "en-US".into(),
            library_from_names: false,
        }
    }

    async fn open(&self) -> Arc<FfiCore> {
        self.open_rescanning_after(RESCAN_AFTER).await
    }

    async fn open_rescanning_after(&self, rescan_after: Duration) -> Arc<FfiCore> {
        FfiCore::open_with(
            self.config(),
            Box::new(self.secrets.clone()),
            Box::new(self.roots.clone()),
            Box::new(self.events.clone()),
            rescan_after,
        )
        .await
        .expect("open core")
    }

    /// Creates a folder of video files and grants it under `address`.
    fn local_folder(&self, address: &str, folder: &str, files: &[&str]) {
        let root = self.dir.join(folder);
        for file in files {
            video(&root.join(file));
        }
        self.roots
            .folders
            .lock()
            .unwrap()
            .insert(address.into(), root);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A sparse file large enough to count as a video.
fn video(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    file.set_len(4 * 1024 * 1024).unwrap();
    // Without a metadata key only titles described by an NFO reach the library.
    let title = path.file_stem().unwrap().to_string_lossy();
    std::fs::write(path.with_extension("nfo"), nfo(&title)).unwrap();
}

fn nfo(title: &str) -> String {
    format!("<movie><title>{title}</title></movie>")
}

fn draft(kind: FfiSourceKind, address: &str) -> FfiSourceDraft {
    FfiSourceDraft {
        kind,
        address: address.into(),
        username: None,
        password: None,
        domain: None,
        trusted_certificate: None,
    }
}

fn by_name() -> FfiFolderOrder {
    FfiFolderOrder {
        field: FfiFolderSortField::Name,
        descending: false,
    }
}

async fn last_snapshot(cursor: &FfiFolderCursor) -> FfiFolderSnapshot {
    let mut last = None;
    while let Some(snapshot) = cursor.next().await.expect("listing") {
        last = Some(snapshot);
    }
    last.expect("a snapshot")
}

fn names(snapshot: &FfiFolderSnapshot) -> Vec<&str> {
    snapshot.entries.iter().map(|e| e.name.as_str()).collect()
}

async fn library_total(core: &FfiCore) -> u64 {
    core.library()
        .get_library_page(FfiLibraryQuery {
            filter: FfiLibraryFilter {
                media_type: None,
                source_id: None,
                watched: None,
                genre: None,
                year_min: None,
                year_max: None,
                resolution: None,
                hdr_format: None,
                keyword: None,
                category: None,
                long_unwatched_days: None,
                any_hdr: false,
            },
            sort: crate::library::FfiLibrarySort::Title,
            direction: crate::library::FfiSortDirection::Asc,
            limit: 100,
            offset: 0,
            poster_badges: false,
        })
        .await
        .expect("library page")
        .total
}

/// WebDAV server with one account, two videos with their NFO files under
/// `/dav/Movies/` and a text file under `/dav/Notes/`. While `hang` is set nothing is answered.
struct Server {
    server: webdav::TestServer,
    password: Arc<Mutex<String>>,
    hang: Arc<AtomicBool>,
}

impl Server {
    async fn start() -> Self {
        Self::start_on(None).await
    }

    /// `addr` restarts a stopped server where it was.
    async fn start_on(addr: Option<std::net::SocketAddr>) -> Self {
        let password = Arc::new(Mutex::new("first".to_string()));
        let hang = Arc::new(AtomicBool::new(false));
        let (expected, hanging) = (Arc::clone(&password), Arc::clone(&hang));
        let handler: webdav::Handler = Arc::new(move |request: webdav::RawRequest| {
            if hanging.load(Ordering::SeqCst) {
                return webdav::TestResponse::Hang;
            }
            let login = base64::engine::general_purpose::STANDARD
                .encode(format!("viewer:{}", expected.lock().unwrap()));
            if request.header("authorization") != Some(format!("Basic {login}").as_str()) {
                return webdav::TestResponse::Response {
                    status: 401,
                    headers: vec![("WWW-Authenticate".into(), "Basic realm=\"t\"".into())],
                    body: Vec::new(),
                };
            }
            if request.method == "GET" && request.path().ends_with(".nfo") {
                return content(&request);
            }
            if request.method != "PROPFIND" {
                return webdav::TestResponse::empty(404);
            }
            listing(&request)
        });
        let server = match addr {
            Some(addr) => webdav::start_plain_on(addr, handler).await,
            None => webdav::start_plain(handler).await,
        };
        Self {
            server,
            password,
            hang,
        }
    }

    fn address(&self) -> String {
        format!("http://{}/dav/", self.server.addr)
    }

    fn draft(&self, password: &str) -> FfiSourceDraft {
        FfiSourceDraft {
            username: Some("viewer".into()),
            password: Some(password.into()),
            ..draft(FfiSourceKind::Webdav, &self.address())
        }
    }
}

const TREE: &[(&str, &[&str])] = &[
    ("/dav/", &["Movies/", "Notes/"]),
    (
        "/dav/Movies/",
        &[
            "Test%20Clip%20Alpha%20(2019).mkv",
            "Test%20Clip%20Alpha%20(2019).nfo",
            "Test%20Clip%20Beta%20(2021).mkv",
            "Test%20Clip%20Beta%20(2021).nfo",
        ],
    ),
    ("/dav/Notes/", &["readme.txt"]),
];

/// The NFO at the requested path, whole or the asked-for range.
fn content(request: &webdav::RawRequest) -> webdav::TestResponse {
    let name = request.path().rsplit('/').next().unwrap_or_default();
    let title = name.trim_end_matches(".nfo").replace("%20", " ");
    let body = nfo(&title).into_bytes();
    let Some(range) = request
        .header("range")
        .and_then(|value| value.strip_prefix("bytes="))
    else {
        return webdav::TestResponse::Response {
            status: 200,
            headers: Vec::new(),
            body,
        };
    };
    let (from, to) = range.split_once('-').unwrap_or((range, ""));
    let from: usize = from.parse().unwrap_or(0);
    let to = to
        .parse::<usize>()
        .map_or(body.len() - 1, |to| to.min(body.len() - 1));
    if from > to {
        return webdav::TestResponse::empty(416);
    }
    webdav::TestResponse::Response {
        status: 206,
        headers: vec![(
            "Content-Range".into(),
            format!("bytes {from}-{to}/{}", body.len()),
        )],
        body: body[from..=to].to_vec(),
    }
}

fn listing(request: &webdav::RawRequest) -> webdav::TestResponse {
    let mut path = request.path().to_string();
    if !path.ends_with('/') {
        path.push('/');
    }
    let Some((_, children)) = TREE.iter().find(|(folder, _)| *folder == path) else {
        return webdav::TestResponse::empty(404);
    };
    let item = |href: String, kind: &str| {
        format!(
            "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{kind}</d:prop>\
             <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
        )
    };
    let folder = "<d:resourcetype><d:collection/></d:resourcetype>";
    let mut body = item(path.clone(), folder);
    if request.header("depth") != Some("0") {
        for child in *children {
            let size = match child.strip_suffix(".nfo") {
                Some(stem) => nfo(&stem.replace("%20", " ")).len(),
                None => 5_000_000,
            };
            let file = format!("<d:resourcetype/><d:getcontentlength>{size}</d:getcontentlength>");
            let kind = if child.ends_with('/') { folder } else { &file };
            body.push_str(&item(format!("{path}{child}"), kind));
        }
    }
    webdav::TestResponse::Response {
        status: 207,
        headers: vec![("Content-Type".into(), "application/xml".into())],
        body: format!(
            "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">{body}</d:multistatus>"
        )
        .into_bytes(),
    }
}
