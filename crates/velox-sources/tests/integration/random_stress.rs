use crate::common;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use common::webdav::*;
use common::*;
use velox_model::library::{FolderKind, LibraryFolderRule, SourceInput, SourceKind};
use velox_protocol::source::BoxFuture;
use velox_sources::*;
use velox_storage::VeloxDatabase;

const MODE_ACCEPT_ALL: u8 = 0;
const MODE_REQUIRE_AUTH: u8 = 1;
const MODE_WRONG_AUTH: u8 = 2;
const MODE_NOT_FOUND: u8 = 3;
const MODE_SERVER_ERROR: u8 = 4;
const MODE_SLOW_CLOSE: u8 = 5;
const MODE_MID_DROP: u8 = 6;

/// A clock whose speed can change while time stays continuous.
///
/// The connection layer takes its network timeouts from the clock, so speeding
/// it up also shrinks them: at 20x, a 20 second connect budget is one real
/// second. It therefore runs at real speed while the test needs requests to
/// succeed, and fast only during the randomized phase.
struct FastClock {
    /// Real time and clock time at the last speed change, and the speed since.
    state: Arc<Mutex<(Instant, Duration, u32)>>,
}

fn clock_now(state: &Mutex<(Instant, Duration, u32)>) -> Duration {
    let (since, base, factor) = *state.lock().unwrap();
    base + since.elapsed() * factor
}

impl FastClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Arc::new(Mutex::new((Instant::now(), Duration::ZERO, 1))),
        })
    }

    fn set_speed(&self, factor: u32) {
        let mut state = self.state.lock().unwrap();
        let (since, base, old) = *state;
        *state = (Instant::now(), base + since.elapsed() * old, factor);
    }
}

impl Clock for FastClock {
    fn now_epoch_sec(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0)
    }
    fn now_monotonic(&self) -> Duration {
        clock_now(&self.state)
    }
    fn sleep_until(&self, target: Duration) -> BoxFuture<'static, ()> {
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            // Short steps, so a sleep already pending follows a speed change.
            loop {
                let left = target.saturating_sub(clock_now(&state));
                if left.is_zero() {
                    break;
                }
                let factor = state.lock().unwrap().2;
                tokio::time::sleep((left / factor).min(Duration::from_millis(10))).await;
            }
        })
    }
}

struct Control {
    mode: AtomicU8,
    mode_epoch: AtomicU64,
    failed_logins: AtomicUsize,
    requests: AtomicUsize,
}

fn read_server_mode(control: &Control) -> (u8, u64) {
    loop {
        let epoch = control.mode_epoch.load(Ordering::SeqCst);
        if !epoch.is_multiple_of(2) {
            std::thread::yield_now();
            continue;
        }
        let mode = control.mode.load(Ordering::SeqCst);
        if control.mode_epoch.load(Ordering::SeqCst) == epoch {
            return (mode, epoch);
        }
    }
}

fn set_server_mode(control: &Control, mode: u8) -> u8 {
    control.mode_epoch.fetch_add(1, Ordering::SeqCst);
    let old = control.mode.swap(mode, Ordering::SeqCst);
    control.mode_epoch.fetch_add(1, Ordering::SeqCst);
    old
}

fn basic_user(request: &RawRequest) -> Option<(String, String)> {
    let header = request.header("authorization")?;
    let encoded = header.strip_prefix("Basic ")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let pair = String::from_utf8(bytes).ok()?;
    let (user, password) = pair.split_once(':')?;
    Some((user.to_string(), password.to_string()))
}

fn xml_body(path: &str, dirs: &[&str], files: &[(&str, u64)]) -> Vec<u8> {
    let mut body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>{path}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
    );
    for dir in dirs {
        body.push_str(&format!(
            r#"<d:response><d:href>{path}{dir}/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
        ));
    }
    for (name, size) in files {
        body.push_str(&format!(
            r#"<d:response><d:href>{path}{name}</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>{size}</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
        ));
    }
    body.push_str("</d:multistatus>");
    body.into_bytes()
}

fn challenge() -> TestResponse {
    TestResponse::Response {
        status: 401,
        headers: vec![("WWW-Authenticate".into(), "Basic realm=\"test\"".into())],
        body: Vec::new(),
    }
}

fn media_bytes(path: &str) -> Vec<u8> {
    if path.contains("subtitle") {
        b"subtitle".to_vec()
    } else {
        (0..1024).map(|index| (index % 251) as u8).collect()
    }
}

fn range_response(request: &RawRequest, body: Vec<u8>) -> TestResponse {
    let total = body.len() as u64;
    if let Some(range) = request.header("range") {
        if let Some(spec) = range.strip_prefix("bytes=") {
            let (start_text, end_text) = spec.split_once('-').unwrap_or(("0", ""));
            let start = start_text.parse::<u64>().unwrap_or(0);
            let end = if end_text.is_empty() {
                total.saturating_sub(1)
            } else {
                end_text.parse::<u64>().unwrap_or(total - 1).min(total - 1)
            };
            if start >= total {
                return TestResponse::Response {
                    status: 416,
                    headers: vec![("Content-Range".into(), format!("bytes */{total}"))],
                    body: Vec::new(),
                };
            }
            let end = end.max(start).min(total - 1);
            let slice = body[(start as usize)..=(end as usize)].to_vec();
            return TestResponse::Response {
                status: 206,
                headers: vec![
                    (
                        "Content-Range".into(),
                        format!("bytes {start}-{end}/{total}"),
                    ),
                    ("Accept-Ranges".into(), "bytes".into()),
                    ("Content-Type".into(), "application/octet-stream".into()),
                ],
                body: slice,
            };
        }
    }
    TestResponse::Response {
        status: 200,
        headers: vec![
            ("Accept-Ranges".into(), "bytes".into()),
            ("Content-Type".into(), "application/octet-stream".into()),
        ],
        body,
    }
}

fn make_handler(control: Arc<Control>) -> Handler {
    Arc::new(move |request: RawRequest| {
        control.requests.fetch_add(1, Ordering::Relaxed);
        let mode = control.mode.load(Ordering::SeqCst);
        match mode {
            MODE_NOT_FOUND => return TestResponse::empty(404),
            MODE_SERVER_ERROR => return TestResponse::empty(500),
            MODE_SLOW_CLOSE => {
                return TestResponse::Delayed {
                    delay: Duration::from_millis(12),
                    inner: Box::new(TestResponse::Close),
                }
            }
            MODE_MID_DROP => {
                return TestResponse::Raw {
                    bytes: b"HTTP/1.1 207 Multi-Status\r\nContent-Length: 500\r\nConnection: close\r\n\r\n<d:multistatus".to_vec(),
                }
            }
            MODE_WRONG_AUTH => {
                if request.header("authorization").is_some() {
                    control.failed_logins.fetch_add(1, Ordering::Relaxed);
                }
                return challenge();
            }
            MODE_REQUIRE_AUTH => {
                let valid = basic_user(&request).is_some_and(|(user, password)| {
                    user == "alice" && (password == "old" || password == "new")
                });
                if !valid {
                    if request.header("authorization").is_some() {
                        control.failed_logins.fetch_add(1, Ordering::Relaxed);
                    }
                    return challenge();
                }
            }
            MODE_ACCEPT_ALL => {}
            _ => {}
        }
        if request.method == "PROPFIND" {
            let raw_path = request.path().to_string();
            let path = raw_path.trim_end_matches('/');
            let prefix = if raw_path.ends_with('/') {
                raw_path.clone()
            } else {
                format!("{raw_path}/")
            };
            if path.starts_with("/dav") && !path.ends_with("/sub") {
                return TestResponse::Response {
                    status: 207,
                    headers: vec![("Content-Type".into(), "application/xml".into())],
                    body: xml_body(
                        &prefix,
                        &["sub"],
                        &[("hello.mkv", 1024), ("subtitle.srt", 8)],
                    ),
                };
            }
            if path.ends_with("/sub") {
                return TestResponse::Response {
                    status: 207,
                    headers: vec![("Content-Type".into(), "application/xml".into())],
                    body: xml_body(&prefix, &[], &[("sub.mkv", 8)]),
                };
            }
            return TestResponse::empty(404);
        }
        if request.method == "GET" || request.method == "HEAD" {
            let path = request.path().to_string();
            if path.ends_with(".mkv") || path.ends_with(".srt") {
                let body = media_bytes(&path);
                let mut response = range_response(&request, body);
                if request.method == "HEAD" {
                    if let TestResponse::Response { headers, .. } = &mut response {
                        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
                    }
                    return TestResponse::Response {
                        status: 206,
                        headers: vec![("Content-Range".into(), "bytes 0-0/1024".into())],
                        body: Vec::new(),
                    };
                }
                return response;
            }
            return TestResponse::empty(404);
        }
        TestResponse::empty(405)
    })
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, max: usize) -> usize {
        (self.next() as usize) % max
    }
}

struct Slot {
    address: String,
    id: u64,
    revision: AtomicU64,
    activity_epoch: AtomicU64,
    active_operations: AtomicUsize,
    password_ok: AtomicBool,
}

async fn db_add_source(
    db: Arc<VeloxDatabase>,
    address: String,
    credential_ref: String,
) -> Result<u64, SourceError> {
    let options = SourceOptions {
        username: Some("alice".into()),
        login_method: Some(LoginMethod::Basic),
        ..Default::default()
    }
    .to_json_string();
    tokio::task::spawn_blocking(move || {
        let input = SourceInput {
            kind: SourceKind::Webdav,
            name: "Random".into(),
            address,
            options,
            credential_ref: Some(credential_ref),
        };
        let rules = vec![LibraryFolderRule {
            path: String::new(),
            included: true,
            kind: FolderKind::Auto,
        }];
        db.create_source_with_library_folders(&input, &rules)
            .map(|source| source.id)
            .map_err(SourceError::from)
    })
    .await
    .map_err(|_| SourceError::Other)?
}

async fn db_list_sources(db: Arc<VeloxDatabase>) -> Vec<u64> {
    tokio::task::spawn_blocking(move || {
        db.list_sources()
            .unwrap_or_default()
            .into_iter()
            .map(|source| source.id)
            .collect()
    })
    .await
    .unwrap_or_default()
}

async fn db_active_refs(db: Arc<VeloxDatabase>) -> Vec<String> {
    tokio::task::spawn_blocking(move || db.list_active_credential_refs().unwrap_or_default())
        .await
        .unwrap_or_default()
}

async fn run_seed(seed: u64, steps: usize) {
    let control = Arc::new(Control {
        mode: AtomicU8::new(MODE_REQUIRE_AUTH),
        mode_epoch: AtomicU64::new(0),
        failed_logins: AtomicUsize::new(0),
        requests: AtomicUsize::new(0),
    });
    let server = start_plain(make_handler(Arc::clone(&control))).await;
    let db_dir = TempDir::new("random-db");
    let db = Arc::new(
        VeloxDatabase::open(db_dir.path.join("velox.db")).expect("open random test database"),
    );
    let store = MemorySecretStore::new();
    let clock = FastClock::new();
    let manager = SourceManager::new(
        Arc::clone(&db),
        store.clone(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        clock.clone(),
    );
    let mut initial_ids = Vec::new();
    let mut initial_addresses = Vec::new();
    for index in 0..4 {
        let slot_address = format!("http://{}/dav{index}", server.addr);
        // The clock still runs at real speed, so on a starved machine the
        // connect timeouts can expire against the local server.
        let deadline = Instant::now() + WAIT;
        let connection = loop {
            let draft = Draft::new(SourceKind::Webdav, &slot_address)
                .with_username("alice")
                .with_password("old");
            match manager.connect(draft).await {
                Err(SourceError::Offline) if Instant::now() < deadline => {}
                result => break result.expect("initial connect"),
            }
        };
        let source = connection.save("Random", false, &[]).await.unwrap();
        initial_ids.push(source.id);
        initial_addresses.push(slot_address);
    }
    let slots = Arc::new(
        (0..4)
            .map(|index| {
                tokio::sync::Mutex::new(Slot {
                    address: initial_addresses[index].clone(),
                    id: initial_ids[index],
                    revision: AtomicU64::new(0),
                    activity_epoch: AtomicU64::new(0),
                    active_operations: AtomicUsize::new(0),
                    password_ok: AtomicBool::new(true),
                })
            })
            .collect::<Vec<_>>(),
    );
    clock.set_speed(20);
    // Re-adding a source below writes the secret and the row without marking
    // the secret as being saved, unlike the manager, so orphan cleanup must not
    // run in between.
    let unmarked_save = Arc::new(tokio::sync::RwLock::new(()));
    let wrong_epochs = Arc::new(AtomicUsize::new(0));
    let update_attempts = Arc::new(AtomicUsize::new(0));
    let mut workers = Vec::new();
    for worker in 0..4usize {
        let manager = Arc::clone(&manager);
        let db = Arc::clone(&db);
        let store = store.clone();
        let control = Arc::clone(&control);
        let slots = Arc::clone(&slots);
        let wrong_epochs = Arc::clone(&wrong_epochs);
        let update_attempts = Arc::clone(&update_attempts);
        let clock = Arc::clone(&clock);
        let unmarked_save = Arc::clone(&unmarked_save);
        let worker_steps = steps / 4;
        workers.push(tokio::spawn(async move {
            let mut rng =
                Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ ((worker as u64 + 1) << 32));
            let operation_budget = Duration::from_millis(250);
            for _ in 0..worker_steps {
                let slot_index = rng.range(slots.len());
                let (id, solo_operation, activity_start) = {
                    let slot = slots[slot_index].lock().await;
                    let active = slot.active_operations.fetch_add(1, Ordering::SeqCst) + 1;
                    let epoch = slot.activity_epoch.fetch_add(1, Ordering::SeqCst) + 1;
                    (slot.id, active == 1, epoch)
                };
                let action = rng.range(100);
                let model_track = action <= 45;
                let model_start = if model_track {
                    let (mode, epoch) = read_server_mode(&control);
                    let status = manager
                        .source_status(id)
                        .await
                        .ok()
                        .flatten()
                        .map(|status| status.state);
                    let (revision, password_ok) = {
                        let slot = slots[slot_index].lock().await;
                        (
                            slot.revision.load(Ordering::SeqCst),
                            slot.password_ok.load(Ordering::SeqCst),
                        )
                    };
                    Some((mode, epoch, revision, password_ok, status))
                } else {
                    None
                };
                let mut op_success: Option<bool> = None;
                let mut stale_failure_possible = false;
                let mut op_detail = String::new();
                match action {
                    0..=17 => {
                        let query = FolderQuery {
                            sort: match rng.range(4) {
                                0 => FolderSort::Name,
                                1 => FolderSort::Modified,
                                2 => FolderSort::Size,
                                _ => FolderSort::Duration,
                            },
                            descending: rng.range(2) == 0,
                            show_all: rng.range(2) == 0,
                        };
                        let path = if rng.range(4) == 0 { "sub" } else { "" };
                        let skip_next = rng.range(5) == 0;
                        let fut = async {
                            let mut cursor = match manager.open_folder(id, path, query).await {
                                Ok(cursor) => cursor,
                                Err(error) => return (false, format!("open {error:?}")),
                            };
                            if skip_next {
                                return (true, String::new());
                            }
                            match cursor.next().await {
                                Some(Ok(_)) => (true, String::new()),
                                Some(Err(error)) => (false, format!("next {error:?}")),
                                None => (false, "no snapshot".into()),
                            }
                        };
                        if let Ok((ok, detail)) =
                            tokio::time::timeout(operation_budget, fut).await
                        {
                            op_success = Some(ok);
                            op_detail = detail;
                        }
                    }
                    18..=25 => {
                        let fut = async {
                            let mut summarizer = match manager.summarize(id, vec![String::new()]).await {
                                Ok(summarizer) => summarizer,
                                Err(error) => return (false, format!("summarize {error:?}")),
                            };
                            match summarizer.next().await {
                                Some(Ok(_)) => (true, String::new()),
                                Some(Err(error)) => (false, format!("summary next {error:?}")),
                                None => (false, "summary empty".into()),
                            }
                        };
                        if let Ok((ok, detail)) =
                            tokio::time::timeout(operation_budget, fut).await
                        {
                            op_success = Some(ok);
                            op_detail = detail;
                        }
                    }
                    26..=39 => {
                        let fs = manager.file_system(id);
                        let fut = async {
                            match rng.range(5) {
                                0 | 1 => match fs.list("").await {
                                    Ok(mut listing) => match listing.next_batch().await {
                                        Some(Ok(_)) => (true, String::new()),
                                        Some(Err(error)) => {
                                            (false, format!("list root batch {error:?}"))
                                        }
                                        None => (false, "list root empty".into()),
                                    },
                                    Err(error) => (false, format!("list root {error:?}")),
                                },
                                2 => match fs.list("sub").await {
                                    Ok(mut listing) => match listing.next_batch().await {
                                        Some(Ok(_)) => (true, String::new()),
                                        Some(Err(error)) => {
                                            (false, format!("list sub batch {error:?}"))
                                        }
                                        None => (false, "list sub empty".into()),
                                    },
                                    Err(error) => (false, format!("list sub {error:?}")),
                                },
                                3 => match fs.stat("hello.mkv").await {
                                    Ok(_) => (true, String::new()),
                                    Err(error) => (false, format!("stat {error:?}")),
                                },
                                _ => {
                                    let small = match fs.read_small("subtitle.srt", 1024).await {
                                        Ok(_) => None,
                                        Err(error) => Some(format!("read_small {error:?}")),
                                    };
                                    let media = match manager.open_media(id, "hello.mkv").await {
                                        Ok(media) => {
                                            let off = (rng.range(64) * 8) as u64;
                                            match media.read_at(off, 8).await {
                                                Ok(_) => None,
                                                Err(error) => Some(format!("read_at {error:?}")),
                                            }
                                        }
                                        Err(error) => Some(format!("open {error:?}")),
                                    };
                                    match (small, media) {
                                        (None, None) => (true, String::new()),
                                        (a, b) => (
                                            false,
                                            format!("{} {}", a.unwrap_or_default(), b.unwrap_or_default()),
                                        ),
                                    }
                                }
                            }
                        };
                        if let Ok((ok, detail)) =
                            tokio::time::timeout(operation_budget, fut).await
                        {
                            op_success = Some(ok);
                            op_detail = detail;
                        }
                    }
                    40..=45 => {
                        let user = rng.range(2) == 0;
                        let result = tokio::time::timeout(
                            operation_budget,
                            manager.check(id, user),
                        )
                        .await;
                        stale_failure_possible =
                            matches!(result, Ok(Err(SourceError::TemporarilyUnavailable)));
                        op_success = result.as_ref().ok().map(Result::is_ok);
                        op_detail = format!("check {result:?}");
                    }
                    46..=59 => {
                        slots[slot_index].lock().await.revision.fetch_add(1, Ordering::SeqCst);
                        update_attempts.fetch_add(1, Ordering::Relaxed);
                        let password = if rng.range(2) == 0 {
                            Secret::new("old")
                        } else {
                            Secret::new("new")
                        };
                        let clear = rng.range(12) == 0;
                        let address = if rng.range(5) == 0 {
                            let current = slots[slot_index].lock().await.address.clone();
                            let alternate = if current.ends_with("-alt") {
                                current.trim_end_matches("-alt").to_string()
                            } else {
                                format!("{current}-alt")
                            };
                            Some(alternate)
                        } else {
                            None
                        };
                        let update = if clear {
                            ConnectionUpdate {
                                username: Some(String::new()),
                                clear_password: rng.range(2) == 0,
                                address,
                                ..Default::default()
                            }
                        } else {
                            ConnectionUpdate {
                                password: Some(password),
                                address,
                                ..Default::default()
                            }
                        };
                        let result = tokio::time::timeout(
                            Duration::from_millis(500),
                            manager.update_connection(id, update),
                        )
                        .await;
                        let password_ok = match &result {
                            Ok(Ok(source)) => {
                                let options = SourceOptions::from_json_str(&source.options);
                                options.username.as_deref() == Some("alice")
                                    && source.credential_ref.is_some()
                            }
                            _ => false,
                        };
                        slots[slot_index]
                            .lock()
                            .await
                            .password_ok
                            .store(password_ok, Ordering::SeqCst);
                        slots[slot_index].lock().await.revision.fetch_add(1, Ordering::SeqCst);
                    }
                    60..=64 => {
                        slots[slot_index].lock().await.revision.fetch_add(1, Ordering::SeqCst);
                        let _ = manager.rename_source(id, "Renamed").await;
                        slots[slot_index].lock().await.revision.fetch_add(1, Ordering::SeqCst);
                    }
                    65..=69 => {
                        slots[slot_index].lock().await.revision.fetch_add(1, Ordering::SeqCst);
                        let _ = manager.set_check_on_open(id, rng.range(2) == 0).await;
                        slots[slot_index].lock().await.revision.fetch_add(1, Ordering::SeqCst);
                    }
                    70..=74 => {
                        slots[slot_index].lock().await.revision.fetch_add(1, Ordering::SeqCst);
                        let fingerprint = format!("{:064x}", rng.next());
                        let _ = manager.trust_certificate(id, &fingerprint).await;
                        slots[slot_index].lock().await.revision.fetch_add(1, Ordering::SeqCst);
                    }
                    75..=77 => {
                        let mut slot_guard = slots[slot_index].lock().await;
                        slot_guard.revision.fetch_add(1, Ordering::SeqCst);
                        let old_id = slot_guard.id;
                        let address = slot_guard.address.clone();
                        if manager.remove_source(old_id).await.is_ok() {
                            let _no_cleanup = unmarked_save.read().await;
                            let reference = new_secret_reference();
                            if store.save(&reference, &Secret::new("old")).is_ok() {
                                if let Ok(new_id) = db_add_source(
                                    Arc::clone(&db),
                                    address.clone(),
                                    reference.clone(),
                                )
                                .await
                                {
                                    slot_guard.id = new_id;
                                    slot_guard.password_ok.store(true, Ordering::SeqCst);
                                } else {
                                    slot_guard.password_ok.store(false, Ordering::SeqCst);
                                    let _ = store.delete(&reference);
                                }
                            } else {
                                slot_guard.password_ok.store(false, Ordering::SeqCst);
                            }
                        }
                        slot_guard.revision.fetch_add(1, Ordering::SeqCst);
                        drop(slot_guard);
                    }
                    78..=79 => {
                        let _no_unmarked_save = unmarked_save.write().await;
                        let _ = manager.clean_orphan_secrets().await;
                    }
                    80..=81 => {
                        manager.on_network_changed();
                    }
                    82..=84 => {
                        manager.set_foreground(rng.range(2) == 0);
                    }
                    _ => {
                        let weights = [
                            MODE_ACCEPT_ALL,
                            MODE_ACCEPT_ALL,
                            MODE_ACCEPT_ALL,
                            MODE_REQUIRE_AUTH,
                            MODE_REQUIRE_AUTH,
                            MODE_REQUIRE_AUTH,
                            MODE_REQUIRE_AUTH,
                            MODE_REQUIRE_AUTH,
                            MODE_WRONG_AUTH,
                            MODE_WRONG_AUTH,
                            MODE_NOT_FOUND,
                            MODE_SERVER_ERROR,
                            MODE_SLOW_CLOSE,
                            MODE_MID_DROP,
                        ];
                        let new_mode = weights[rng.range(weights.len())];
                        let old = set_server_mode(&control, new_mode);
                        if new_mode == MODE_WRONG_AUTH && old != MODE_WRONG_AUTH {
                            wrong_epochs.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                if let (Some((mode, epoch, revision, password_ok, status)), Some(success)) =
                    (model_start, op_success)
                {
                    let (mode_after, epoch_after) = read_server_mode(&control);
                    let slot = slots[slot_index].lock().await;
                    let revision_after = slot.revision.load(Ordering::SeqCst);
                    let id_after = slot.id;
                    let activity_after = slot.activity_epoch.load(Ordering::SeqCst);
                    drop(slot);
                    let healthy = matches!(mode, MODE_ACCEPT_ALL | MODE_REQUIRE_AUTH)
                        && matches!(mode_after, MODE_ACCEPT_ALL | MODE_REQUIRE_AUTH);
                    let blocked = status != Some(SourceState::Online);
                    if healthy
                        && !blocked
                        && password_ok
                        && solo_operation
                        && activity_after == activity_start
                        && epoch == epoch_after
                        && revision == revision_after
                        && id == id_after
                        && !success
                    {
                        let after_status = manager
                            .source_status(id)
                            .await
                            .ok()
                            .flatten()
                            .map(|status| status.state);
                        // A check that started while the server was still failing
                        // may answer this one, either because it was in flight or
                        // through the 2 s reuse of a failed result. After that, a
                        // healthy server has to pass.
                        let mut violated = after_status == Some(SourceState::Online);
                        if violated && stale_failure_possible {
                            clock.sleep(Duration::from_secs(3)).await;
                            let again = tokio::time::timeout(WAIT, manager.check(id, false)).await;
                            violated = !matches!(again, Ok(Ok(_)))
                                && read_server_mode(&control) == (mode_after, epoch_after)
                                && slots[slot_index].lock().await.revision.load(Ordering::SeqCst)
                                    == revision;
                        }
                        if violated {
                            panic!(
                                "seed {seed} model violation: server healthy, credentials valid, source untouched, action {action} failed: {op_detail} status {:?} -> {:?} mode {mode}->{mode_after} rev {revision}->{revision_after} epoch {epoch}->{epoch_after}",
                                status, after_status
                            );
                        }
                    }
                }
                {
                    let slot = slots[slot_index].lock().await;
                    slot.activity_epoch.fetch_add(1, Ordering::SeqCst);
                    slot.active_operations.fetch_sub(1, Ordering::SeqCst);
                }
                if rng.range(8) == 0 {
                    tokio::task::yield_now().await;
                }
            }
        }));
    }
    manager.set_foreground(true);
    for worker in workers {
        worker.await.unwrap();
    }

    // Stop all background work and make the server healthy for verification.
    set_server_mode(&control, MODE_ACCEPT_ALL);
    manager.set_foreground(false);
    manager.set_foreground(true);
    let active_ids = db_list_sources(Arc::clone(&db)).await;
    assert!(!active_ids.is_empty(), "seed {seed} had no active sources");
    // Let the two-second failed-check cache expire on the accelerated clock
    // without reconnecting or modifying any source.
    tokio::time::sleep(Duration::from_millis(150)).await;
    clock.set_speed(1);
    // Without calling reconnect first, every source that is not locked out must
    // recover on a plain listing.
    for &id in &active_ids {
        let before = manager.source_status(id).await.unwrap().unwrap();
        if before.state == SourceState::WrongPassword {
            continue;
        }
        let fs = manager.file_system(id);
        let result = tokio::time::timeout(WAIT, async {
            let mut listing = fs.list("").await?;
            match listing.next_batch().await {
                Some(Ok(_)) => Ok::<(), velox_protocol::ProtocolError>(()),
                Some(Err(error)) => Err(error),
                None => Err(velox_protocol::ProtocolError::InvalidResponse(
                    "empty listing".into(),
                )),
            }
        })
        .await
        .expect("direct list stuck");
        assert!(
            result.is_ok(),
            "seed {seed} source {id} status {:?} failed direct list before reconnect: {result:?}",
            before.state
        );
        let after = manager.source_status(id).await.unwrap().unwrap();
        assert_eq!(
            after.state,
            SourceState::Online,
            "seed {seed} source {id} did not become online after direct list"
        );
    }
    for &id in &active_ids {
        let result = tokio::time::timeout(WAIT, manager.reconnect(id))
            .await
            .expect("reconnect stuck");
        let result = result.expect("reconnect failed");
        assert_eq!(result.state, SourceState::Online);
        let status = manager.source_status(id).await.unwrap().unwrap();
        assert_eq!(status.state, SourceState::Online);
    }
    let active = db_active_refs(Arc::clone(&db)).await;
    for reference in &active {
        assert!(
            store.get(reference).is_some(),
            "dangling credential ref {reference}"
        );
    }
    let _ = manager.clean_orphan_secrets().await.unwrap();
    let keys = store.keys();
    for key in &keys {
        assert!(
            active.contains(key),
            "orphan secret remained after cleanup: {key}"
        );
    }
    for reference in &active {
        assert!(keys.contains(reference));
    }
    let failed_logins = control.failed_logins.load(Ordering::Relaxed);
    let max_allowed =
        update_attempts.load(Ordering::Relaxed) + wrong_epochs.load(Ordering::Relaxed) * 12;
    assert!(
        failed_logins <= max_allowed,
        "failed logins {failed_logins} exceeded bound {max_allowed}"
    );
    drop(manager);
    drop(server);
    drop(control);
    drop(store);
    drop(slots);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multithread_randomized_stress_five_seeds() {
    let _limit = time_limit();
    let baseline = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks();
    for seed in [1u64, 7, 42, 0x5eed, 0xdead_beef] {
        run_seed(seed, 2000).await;
        let deadline = Instant::now() + WAIT;
        loop {
            let alive = tokio::runtime::Handle::current()
                .metrics()
                .num_alive_tasks();
            if alive <= baseline {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "seed {seed}: {alive} tasks still alive (baseline {baseline})"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn five_hundred_random_cancellations_leave_operations_fast() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let fs = FakeFs::new(Some(Arc::new(clock.clone())));
    fs.set_dir("", vec![make_file("a.mkv", "a.mkv", 1, None)]);
    fs.set_check_delay(Some(Duration::from_secs(5)));
    fs.set_list_delay("", Duration::from_secs(5));
    let db = memory_db();
    let factory = TestFactory::new();
    factory.set_default(fs.clone());
    let manager = SourceManager::with_factory(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
        factory,
    );
    let id = add_source(
        &db,
        SourceKind::Webdav,
        "NAS",
        "https://nas.example/dav/",
        "",
        None,
        &[],
    )
    .id;
    let mut tasks = Vec::new();
    for index in 0..500 {
        let manager = Arc::clone(&manager);
        tasks.push(tokio::spawn(async move {
            if index % 2 == 0 {
                let cursor = manager
                    .open_folder(id, "", FolderQuery::default())
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_micros((index % 7) as u64 * 50)).await;
                drop(cursor);
            } else {
                let fs = manager.file_system(id);
                let _ = fs.list("").await;
            }
        }));
    }
    let wait_deadline = Instant::now() + WAIT;
    while fs.check_started() == 0 && Instant::now() < wait_deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(fs.check_started() > 0);
    for task in &tasks {
        task.abort();
    }
    for task in tasks {
        let _ = task.await;
    }
    clock.advance_secs(5);
    fs.set_list_delay("", Duration::ZERO);
    // The fake clock is not advanced again, so a listing that waited for any
    // left-over delay or timeout would never return.
    let listing = tokio::time::timeout(WAIT, async {
        let fs = manager.file_system(id);
        fs.list("").await
    })
    .await
    .expect("operation blocked after cancellations");
    assert!(listing.is_ok(), "listing failed");
    let _ = fs;
}
