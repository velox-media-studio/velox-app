use crate::common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use common::webdav::*;
use common::*;
use velox_model::library::{FolderKind, SourceKind};
use velox_smb::SmbAuth;
use velox_sources::*;
use velox_storage::VeloxDatabase;

fn real_manager(
    clock: &FakeClock,
    store: Arc<dyn SecretStore>,
) -> (Arc<SourceManager>, Arc<VeloxDatabase>) {
    let db = memory_db();
    let manager = SourceManager::new(
        Arc::clone(&db),
        store,
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(clock.clone()),
    );
    (manager, db)
}

fn basic_header(user: &str, password: &str) -> String {
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
    )
}

fn webdav_xml(path: &str, dirs: &[&str], files: &[(&str, u64)]) -> String {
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
    body
}

struct HookStore {
    inner: Arc<MemorySecretStore>,
    armed: AtomicBool,
    started: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl HookStore {
    fn new(
        started: std::sync::mpsc::SyncSender<()>,
        release: std::sync::mpsc::Receiver<()>,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: MemorySecretStore::new(),
            armed: AtomicBool::new(false),
            started: Mutex::new(Some(started)),
            release: Mutex::new(Some(release)),
        })
    }
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }
}

impl SecretStore for HookStore {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError> {
        self.inner.load(reference)
    }
    fn save(&self, reference: &str, secret: &Secret) -> Result<(), SecretStoreError> {
        if self.armed.swap(false, Ordering::SeqCst) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let receiver = self.release.lock().unwrap().take();
            if let Some(receiver) = receiver {
                let _ = receiver.recv();
            }
        }
        self.inner.save(reference, secret)
    }
    fn delete(&self, reference: &str) -> Result<(), SecretStoreError> {
        self.inner.delete(reference)
    }
    fn list(&self) -> Result<Vec<String>, SecretStoreError> {
        self.inner.list()
    }
}

async fn wait_for_state(
    manager: &Arc<SourceManager>,
    id: u64,
    expected: SourceState,
    timeout: Duration,
) {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(Some(status)) = manager.source_status(id).await {
            if status.state == expected {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "state did not become {expected:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn cancelled_update_commit_still_rotates_secret() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let server = start_plain(make_webdav_handler(
        ServerAuth::AnyBasic {
            user: "alice".into(),
            passwords: vec!["old".into(), "new".into()],
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
    let store = HookStore::new(started_tx, release_rx);
    let (manager, db) = real_manager(&clock, store.clone());
    let address = format!("http://{}/dav", server.addr);
    let source = manager
        .connect(
            Draft::new(SourceKind::Webdav, &address)
                .with_username("alice")
                .with_password("old"),
        )
        .await
        .unwrap()
        .save("NAS", false, &[])
        .await
        .unwrap();
    let old_ref = source.credential_ref.clone().unwrap();
    store.arm();
    let update = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move {
            manager
                .update_connection(
                    source.id,
                    ConnectionUpdate {
                        password: Some(Secret::new("new")),
                        ..Default::default()
                    },
                )
                .await
        }
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    update.abort();
    let _ = update.await;
    release_tx.send(()).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        let current = db.get_source(source.id).unwrap().unwrap();
        // The old secret is deleted after the row switches to the new one.
        if current.credential_ref.as_deref() != Some(old_ref.as_str())
            && store.inner.get(&old_ref).is_none()
        {
            let new_ref = current.credential_ref.clone().unwrap();
            assert_eq!(store.inner.get(&new_ref).as_deref(), Some("new"));
            assert_eq!(store.inner.len(), 1);
            break;
        }
        assert!(Instant::now() < deadline, "commit did not finish");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    wait_for_state(
        &manager,
        source.id,
        SourceState::Online,
        Duration::from_secs(1),
    )
    .await;
}

#[tokio::test]
async fn concurrent_rename_and_password_update_keep_both_changes() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let server = start_plain(make_webdav_handler(
        ServerAuth::AnyBasic {
            user: "alice".into(),
            passwords: vec!["old".into(), "new".into()],
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
    let store = HookStore::new(started_tx, release_rx);
    let (manager, db) = real_manager(&clock, store.clone());
    let address = format!("http://{}/dav", server.addr);
    let source = manager
        .connect(
            Draft::new(SourceKind::Webdav, &address)
                .with_username("alice")
                .with_password("old"),
        )
        .await
        .unwrap()
        .save("NAS", false, &[])
        .await
        .unwrap();
    store.arm();
    let update = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move {
            manager
                .update_connection(
                    source.id,
                    ConnectionUpdate {
                        password: Some(Secret::new("new")),
                        ..Default::default()
                    },
                )
                .await
        }
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    let rename = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.rename_source(source.id, "Renamed").await }
    });
    // Gives the rename time to start. Starting later only tests less.
    tokio::time::sleep(Duration::from_millis(30)).await;
    release_tx.send(()).unwrap();
    let updated = update.await.unwrap().unwrap();
    let renamed = rename.await.unwrap().unwrap();
    assert_eq!(renamed.name, "Renamed");
    assert_ne!(updated.credential_ref, source.credential_ref);
    let current = db.get_source(source.id).unwrap().unwrap();
    assert_eq!(current.name, "Renamed");
    assert_eq!(current.credential_ref, updated.credential_ref);
    let reference = current.credential_ref.unwrap();
    assert_eq!(store.inner.get(&reference).as_deref(), Some("new"));
    assert_eq!(store.inner.len(), 1);
}

#[tokio::test]
async fn old_check_timeout_after_connection_update_does_not_mark_new_offline() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let inner_handler = make_webdav_handler(
        ServerAuth::Anonymous,
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    );
    let hang = Arc::new(AtomicBool::new(false));
    let hang_handler = Arc::clone(&hang);
    let old_handler: Handler = Arc::new(move |request| {
        if hang_handler.load(Ordering::SeqCst) {
            TestResponse::Hang
        } else {
            inner_handler(request)
        }
    });
    let old_server = start_plain(old_handler).await;
    let new_server = start_plain(make_webdav_handler(
        ServerAuth::Anonymous,
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let (manager, db) = real_manager(&clock, MemorySecretStore::new());
    let old_address = format!("http://{}/dav", old_server.addr);
    let source = manager
        .connect(Draft::new(SourceKind::Webdav, &old_address))
        .await
        .unwrap()
        .save("NAS", false, &[])
        .await
        .unwrap();
    hang.store(true, Ordering::SeqCst);
    let requests_before = old_server.requests.load(Ordering::SeqCst);
    let old_check = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.reconnect(source.id).await }
    });
    wait_for(|| (old_server.requests.load(Ordering::SeqCst) > requests_before).then_some(())).await;
    let new_address = format!("http://{}/dav", new_server.addr);
    let updated = manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                address: Some(new_address.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(updated.address.starts_with(&new_address));
    assert_eq!(
        manager
            .source_status(source.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SourceState::Online
    );
    // The stale waiter retries on the new generation; let the new check finish
    // before advancing fake time past the old hanging request's timeout.
    let retried = tokio::time::timeout(WAIT, old_check)
        .await
        .expect("stale waiter did not retry")
        .unwrap();
    assert!(retried.is_ok(), "{retried:?}");
    clock.advance_secs(20);
    // Checks that the old request's timeout changes nothing.
    settle().await;
    assert_eq!(
        manager
            .source_status(source.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SourceState::Online
    );
    let mut listing = manager.file_system(source.id).list("").await.unwrap();
    let batch = listing.next_batch().await.unwrap().unwrap();
    assert!(batch.iter().any(|entry| entry.name == "hello.mkv"));
    assert!(db
        .get_source(source.id)
        .unwrap()
        .unwrap()
        .address
        .starts_with(&new_address));
}

#[tokio::test]
async fn old_password_401_after_update_does_not_lock_new_connection() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let inner = make_webdav_handler(
        ServerAuth::AnyBasic {
            user: "alice".into(),
            passwords: vec!["old".into(), "new".into()],
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    );
    let slow_old = Arc::new(AtomicBool::new(false));
    let slow_old_handler = Arc::clone(&slow_old);
    let old_arrived = Arc::new(AtomicBool::new(false));
    let old_arrived_handler = Arc::clone(&old_arrived);
    let old_header = basic_header("alice", "old");
    let handler: Handler = Arc::new(move |request| {
        let is_old = request.header("authorization") == Some(old_header.as_str());
        if slow_old_handler.load(Ordering::SeqCst) && is_old {
            old_arrived_handler.store(true, Ordering::SeqCst);
            return TestResponse::Delayed {
                delay: Duration::from_millis(400),
                inner: Box::new(TestResponse::Response {
                    status: 401,
                    headers: vec![("WWW-Authenticate".into(), "Basic realm=\"test\"".into())],
                    body: Vec::new(),
                }),
            };
        }
        inner(request)
    });
    let server = start_plain(handler).await;
    let (manager, db) = real_manager(&clock, MemorySecretStore::new());
    let address = format!("http://{}/dav", server.addr);
    let source = manager
        .connect(
            Draft::new(SourceKind::Webdav, &address)
                .with_username("alice")
                .with_password("old"),
        )
        .await
        .unwrap()
        .save("NAS", false, &[])
        .await
        .unwrap();
    slow_old.store(true, Ordering::SeqCst);
    let old_request = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move { manager.file_system(source.id).list("").await.map(|_| ()) }
    });
    wait_until("the old-password request to reach the server", || {
        old_arrived.load(Ordering::SeqCst)
    })
    .await;
    manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                password: Some(Secret::new("new")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let _ = old_request.await.unwrap();
    assert_eq!(
        manager
            .source_status(source.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SourceState::Online
    );
    let mut listing = tokio::time::timeout(WAIT, manager.file_system(source.id).list(""))
        .await
        .unwrap()
        .unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());
    assert!(db
        .get_source(source.id)
        .unwrap()
        .unwrap()
        .credential_ref
        .is_some());
}

#[tokio::test]
async fn http_to_https_same_host_redirect_with_login_is_saved() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let (cert, key, fingerprint) = self_signed(vec!["localhost".into()]);
    let tls_handler = make_webdav_handler(
        ServerAuth::Basic {
            user: "alice".into(),
            password: "pw".into(),
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    );
    let (tls_server, _) =
        start_tls_dynamic(cert.clone(), key.clone(), cert, key, tls_handler).await;
    let tls_port = tls_server.addr.port();
    let redirect_target = format!("https://localhost:{tls_port}/dav/");
    let http_server = start_plain(Arc::new(move |_request| {
        TestResponse::redirect(302, &redirect_target)
    }))
    .await;
    let (manager, db) = real_manager(&clock, MemorySecretStore::new());
    let address = format!("http://localhost:{}/dav", http_server.addr.port());
    let connection = manager
        .connect(
            Draft::new(SourceKind::Webdav, &address)
                .with_username("alice")
                .with_password("pw")
                .with_trusted_fingerprint(&fingerprint),
        )
        .await
        .unwrap();
    assert_eq!(connection.login_method(), Some(LoginMethod::Basic));
    assert_eq!(
        connection.canonical_address(),
        format!("https://localhost:{tls_port}/dav/")
    );
    let source = connection.save("TLS", false, &[]).await.unwrap();
    assert!(source.address.starts_with("https://localhost:"));
    assert!(db
        .get_source(source.id)
        .unwrap()
        .unwrap()
        .address
        .starts_with("https://"));
}

#[tokio::test]
async fn https_to_http_redirect_is_never_accepted() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let (cert, key, fingerprint) = self_signed(vec!["localhost".into()]);
    let handler: Handler =
        Arc::new(|_request| TestResponse::redirect(302, "http://localhost:9/elsewhere"));
    let (tls_server, _) = start_tls_dynamic(cert.clone(), key.clone(), cert, key, handler).await;
    let (manager, db) = real_manager(&clock, MemorySecretStore::new());
    let address = format!("https://localhost:{}/dav", tls_server.addr.port());
    let result = manager
        .connect(Draft::new(SourceKind::Webdav, &address).with_trusted_fingerprint(&fingerprint))
        .await;
    assert!(result.is_err(), "https -> http redirect must be rejected");
    assert!(db.list_sources().unwrap().is_empty());
}

fn auth_webdav_handler() -> Handler {
    Arc::new(|request: RawRequest| {
        if request.method != "PROPFIND" {
            return TestResponse::empty(405);
        }
        let user = request
            .header("authorization")
            .and_then(|header| {
                header
                    .strip_prefix("Basic ")
                    .and_then(|encoded| {
                        base64::engine::general_purpose::STANDARD
                            .decode(encoded)
                            .ok()
                    })
                    .and_then(|bytes| String::from_utf8(bytes).ok())
            })
            .and_then(|pair| {
                pair.split_once(':')
                    .map(|(u, p)| (u.to_string(), p.to_string()))
            });
        let Some((user, password)) = user else {
            return TestResponse::Response {
                status: 401,
                headers: vec![("WWW-Authenticate".into(), "Basic realm=\"test\"".into())],
                body: Vec::new(),
            };
        };
        let allowed =
            (user == "alice" && password == "pw1") || (user == "bob" && password == "pw2");
        if !allowed {
            return TestResponse::Response {
                status: 401,
                headers: vec![("WWW-Authenticate".into(), "Basic realm=\"test\"".into())],
                body: Vec::new(),
            };
        }
        let path = request.path().to_string();
        let norm = path.trim_end_matches('/');
        if norm == "/dav" {
            let body = webdav_xml(&path, &["locked", "movies"], &[]);
            return TestResponse::Response {
                status: 207,
                headers: vec![("Content-Type".into(), "application/xml".into())],
                body: body.into_bytes(),
            };
        }
        if norm == "/dav/locked" {
            if user == "alice" {
                return TestResponse::Response {
                    status: 401,
                    headers: vec![("WWW-Authenticate".into(), "Basic realm=\"test\"".into())],
                    body: Vec::new(),
                };
            }
            let body = webdav_xml(&path, &[], &[("unlocked.mkv", 4)]);
            return TestResponse::Response {
                status: 207,
                headers: vec![("Content-Type".into(), "application/xml".into())],
                body: body.into_bytes(),
            };
        }
        if norm == "/dav/movies" {
            let body = webdav_xml(&path, &[], &[("a.mkv", 4)]);
            return TestResponse::Response {
                status: 207,
                headers: vec![("Content-Type".into(), "application/xml".into())],
                body: body.into_bytes(),
            };
        }
        TestResponse::empty(404)
    })
}

#[tokio::test]
async fn summaries_lock_webdav_subfolder_and_cache_follows_account() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let server = start_plain(auth_webdav_handler()).await;
    let (manager, _db) = real_manager(&clock, MemorySecretStore::new());
    let address = format!("http://{}/dav", server.addr);
    let alice_draft = Draft::new(SourceKind::Webdav, &address)
        .with_username("alice")
        .with_password("pw1");
    let connection = manager.connect(alice_draft).await.unwrap();
    // Unsaved connection subfolder 401 is locked too.
    let mut draft_summarizer = connection.summarize(vec!["locked".into()]).await;
    let draft_locked = draft_summarizer.next().await.unwrap().unwrap();
    assert!(draft_locked.locked);
    let draft_suggestions = connection.suggest_folders().await;
    assert!(draft_suggestions
        .items
        .iter()
        .any(|item| item.path == "locked" && item.locked));
    assert!(draft_suggestions
        .items
        .iter()
        .any(|item| item.path == "movies"
            && item.selected
            && item.kind == Some(FolderKind::Movie)));
    let source = connection.save("NAS", false, &[]).await.unwrap();

    let mut summarizer = manager
        .summarize(source.id, vec!["locked".into()])
        .await
        .unwrap();
    let locked = summarizer.next().await.unwrap().unwrap();
    assert!(locked.locked);
    assert_eq!(locked.locked_account.as_deref(), Some("alice"));

    // Change account; the cached locked result must not leak into bob's view.
    manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                username: Some("bob".into()),
                password: Some(Secret::new("pw2")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut summarizer = manager
        .summarize(source.id, vec!["locked".into()])
        .await
        .unwrap();
    let unlocked = summarizer.next().await.unwrap().unwrap();
    assert!(!unlocked.locked, "old account's locked summary leaked");
    assert_eq!(unlocked.video_count, 1);
}

#[tokio::test]
async fn update_connection_can_clear_login_and_anonymous_source_does_not_store_secret() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let anonymous_server = start_plain(make_webdav_handler(
        ServerAuth::Anonymous,
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let store = MemorySecretStore::new();
    let (manager, db) = real_manager(&clock, store.clone());
    let anonymous = manager
        .connect(
            Draft::new(
                SourceKind::Webdav,
                format!("http://{}/dav", anonymous_server.addr),
            )
            .with_username("alice")
            .with_password("pw"),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.login_method(), Some(LoginMethod::Anonymous));
    let source = anonymous.save("Anon", false, &[]).await.unwrap();
    assert_eq!(source.credential_ref, None);
    assert_eq!(store.len(), 0);

    let inner = make_webdav_handler(
        ServerAuth::AnyBasic {
            user: "alice".into(),
            passwords: vec!["pw".into()],
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    );
    let clear_mode = Arc::new(AtomicBool::new(false));
    let clear_mode_handler = Arc::clone(&clear_mode);
    let handler: Handler = Arc::new(move |request| {
        if clear_mode_handler.load(Ordering::SeqCst) && request.header("authorization").is_none() {
            let path = request.path().to_string();
            let body = webdav_xml(&path, &[], &[("hello.mkv", 4)]);
            return TestResponse::Response {
                status: 207,
                headers: vec![("Content-Type".into(), "application/xml".into())],
                body: body.into_bytes(),
            };
        }
        inner(request)
    });
    let server = start_plain(handler).await;
    let address = format!("http://{}/dav", server.addr);
    let store2 = MemorySecretStore::new();
    let (manager2, db2) = real_manager(&clock, store2.clone());
    let source = manager2
        .connect(
            Draft::new(SourceKind::Webdav, &address)
                .with_username("alice")
                .with_password("pw"),
        )
        .await
        .unwrap()
        .save("NAS", false, &[])
        .await
        .unwrap();
    let old_ref = source.credential_ref.clone().unwrap();
    assert_eq!(store2.get(&old_ref).as_deref(), Some("pw"));
    clear_mode.store(true, Ordering::SeqCst);
    let updated = manager2
        .update_connection(
            source.id,
            ConnectionUpdate {
                username: Some(String::new()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.credential_ref, None);
    assert!(store2.get(&old_ref).is_none());
    assert_eq!(store2.len(), 0);
    let current = db2.get_source(source.id).unwrap().unwrap();
    assert_eq!(current.credential_ref, None);
    let options = SourceOptions::from_json_str(&current.options);
    assert_eq!(options.username, None);
    assert_eq!(options.login_method, Some(LoginMethod::Anonymous));
    let mut listing = manager2.file_system(source.id).list("").await.unwrap();
    assert!(listing.next_batch().await.unwrap().is_ok());
    let _ = (db, source.id);
}

#[tokio::test]
async fn server_5xx_returns_temporarily_unavailable_and_keeps_source_online() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let inner = make_webdav_handler(
        ServerAuth::Anonymous,
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    );
    let handler: Handler = Arc::new(move |request| {
        if request.path().contains("movies") {
            TestResponse::empty(500)
        } else {
            inner(request)
        }
    });
    let server = start_plain(handler).await;
    let (manager, _db) = real_manager(&clock, MemorySecretStore::new());
    let address = format!("http://{}/dav", server.addr);
    let source = manager
        .connect(Draft::new(SourceKind::Webdav, &address))
        .await
        .unwrap()
        .save("NAS", false, &[])
        .await
        .unwrap();
    let _ = manager.file_system(source.id).list("").await.unwrap();
    let err = manager
        .file_system(source.id)
        .list("movies")
        .await
        .err()
        .unwrap();
    assert!(matches!(err, velox_protocol::ProtocolError::Transient(_)));
    assert_eq!(
        manager
            .source_status(source.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SourceState::Online
    );
    let mut cursor = manager
        .open_folder(source.id, "movies", FolderQuery::default())
        .await
        .unwrap();
    let error = cursor.next().await.unwrap().unwrap_err();
    assert_eq!(error, SourceError::TemporarilyUnavailable);
    assert_eq!(error.category_name(), "temporarily_unavailable");
    assert_eq!(
        manager
            .source_status(source.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SourceState::Online
    );
}

#[test]
fn smb_username_with_domain_prefix_is_split_when_domain_empty() {
    let auth = velox_sources::backend::smb_auth_for(
        Some("WORKGROUP\\alice"),
        Some(&Secret::new("pw")),
        None,
    );
    match auth {
        SmbAuth::Credentials {
            username, domain, ..
        } => {
            assert_eq!(username, "alice");
            assert_eq!(domain.as_deref(), Some("WORKGROUP"));
        }
        other => panic!("expected credentials, got {other:?}"),
    }
    let auth = velox_sources::backend::smb_auth_for(
        Some("WORKGROUP\\alice"),
        Some(&Secret::new("pw")),
        Some("OTHER"),
    );
    match auth {
        SmbAuth::Credentials {
            username, domain, ..
        } => {
            assert_eq!(username, "WORKGROUP\\alice");
            assert_eq!(domain.as_deref(), Some("OTHER"));
        }
        other => panic!("expected credentials, got {other:?}"),
    }
}

#[tokio::test]
async fn folders_listed_while_adding_a_source_are_found_once_it_is_saved() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let server = start_plain(auth_webdav_handler()).await;
    let (manager, db) = real_manager(&clock, MemorySecretStore::new());
    let address = format!("http://{}/dav", server.addr);
    let draft = || {
        Draft::new(SourceKind::Webdav, &address)
            .with_username("alice")
            .with_password("pw1")
    };
    let found = || {
        let query = velox_model::library::SearchQuery {
            text: "a".into(),
            scope: None,
            limit: 20,
        };
        let results = db.search(db.begin_search(), &query).expect("search");
        results
            .files
            .items
            .into_iter()
            .map(|file| file.path)
            .collect::<Vec<_>>()
    };

    let dropped = manager.connect(draft()).await.unwrap();
    dropped.suggest_folders().await;
    drop(dropped);

    let connection = manager.connect(draft()).await.unwrap();
    connection.suggest_folders().await;
    assert!(
        found().is_empty(),
        "nothing is kept before the source is saved"
    );
    let asked = server.requests.load(Ordering::SeqCst);
    connection.save("NAS", false, &[]).await.unwrap();
    assert_eq!(
        server.requests.load(Ordering::SeqCst),
        asked,
        "saving asks the source nothing"
    );
    // One hit: nothing was kept for the connection that was not saved.
    assert_eq!(found(), ["movies/a.mkv"]);
}
