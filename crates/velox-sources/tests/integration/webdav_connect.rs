use crate::common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::webdav::*;
use common::*;
use tokio_util::sync::CancellationToken;
use velox_model::library::{FolderKind, SourceKind};
use velox_sources::*;
use velox_storage::VeloxDatabase;

fn webdav_manager(
    clock: &FakeClock,
    secrets: Arc<dyn SecretStore>,
    cache: Option<&TempDir>,
) -> (Arc<SourceManager>, Arc<VeloxDatabase>) {
    let db = memory_db();
    let mut config = SourceManagerConfig::default();
    if let Some(cache) = cache {
        config = config.with_cache_dir(&cache.path);
    }
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let manager = SourceManager::new(
        Arc::clone(&db),
        secrets,
        PathLocalRoots::boxed(),
        config,
        clock_arc,
    );
    (manager, db)
}

#[tokio::test]
async fn basic_auth_probe_success_and_wrong_password_counts_one_login() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let attempts = Arc::new(AtomicUsize::new(0));
    let schemes = Arc::new(Mutex::new(Vec::new()));
    let server = start_plain(make_webdav_handler(
        ServerAuth::Basic {
            user: "alice".into(),
            password: "secret".into(),
        },
        Arc::clone(&attempts),
        Arc::clone(&schemes),
    ))
    .await;
    let (manager, db) = webdav_manager(&clock, MemorySecretStore::new(), None);
    let address = format!("http://{}/dav", server.addr);
    let draft = Draft::new(SourceKind::Webdav, &address)
        .with_username("alice")
        .with_password("secret");
    let connection = manager.connect(draft).await.unwrap();
    assert_eq!(connection.login_method(), Some(LoginMethod::Basic));
    assert!(connection.is_unencrypted());
    assert_eq!(connection.canonical_address(), format!("{address}/"));
    assert_eq!(connection.existing_source_id(), None);
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    let snapshot = connection
        .list_folder("", FolderQuery::default())
        .await
        .unwrap();
    assert!(snapshot.entries.iter().any(|e| e.name == "hello.mkv"));
    drop(connection);
    assert!(db.list_sources().unwrap().is_empty());
    let before_wrong = attempts.load(Ordering::SeqCst);

    let wrong = Draft::new(SourceKind::Webdav, &address)
        .with_username("alice")
        .with_password("wrong");
    let err = manager.connect(wrong).await.unwrap_err();
    assert_eq!(err, SourceError::WrongPassword);
    // Exactly one new Authorization attempt for the wrong password connect.
    assert_eq!(attempts.load(Ordering::SeqCst), before_wrong + 1);
}

#[tokio::test]
async fn digest_preferred_over_basic_and_wrong_password_login_count_is_one() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let attempts = Arc::new(AtomicUsize::new(0));
    let schemes = Arc::new(Mutex::new(Vec::new()));
    let server = start_plain(make_webdav_handler(
        ServerAuth::BasicAndDigest {
            user: "alice".into(),
            password: "digest-secret".into(),
        },
        Arc::clone(&attempts),
        Arc::clone(&schemes),
    ))
    .await;
    let (manager, _db) = webdav_manager(&clock, MemorySecretStore::new(), None);
    let address = format!("http://{}/dav", server.addr);
    let draft = Draft::new(SourceKind::Webdav, &address)
        .with_username("alice")
        .with_password("digest-secret");
    let connection = manager.connect(draft).await.unwrap();
    assert_eq!(connection.login_method(), Some(LoginMethod::Digest));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    let seen = schemes.lock().unwrap().clone();
    assert!(seen.iter().any(|s| s == "digest"));
    assert!(!seen.iter().any(|s| s == "basic"));

    let wrong = Draft::new(SourceKind::Webdav, &address)
        .with_username("alice")
        .with_password("bad");
    let err = manager.connect(wrong).await.unwrap_err();
    assert_eq!(err, SourceError::WrongPassword);
    // Only one additional Digest Authorization header was sent.
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn anonymous_webdav_and_credentials_in_address_are_used_when_fields_empty() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let attempts = Arc::new(AtomicUsize::new(0));
    let schemes = Arc::new(Mutex::new(Vec::new()));
    let server = start_plain(make_webdav_handler(
        ServerAuth::Anonymous,
        Arc::clone(&attempts),
        Arc::clone(&schemes),
    ))
    .await;
    let (manager, _db) = webdav_manager(&clock, MemorySecretStore::new(), None);
    let address = format!("http://{}/dav", server.addr);
    let connection = manager
        .connect(Draft::new(SourceKind::Webdav, &address))
        .await
        .unwrap();
    assert_eq!(connection.login_method(), Some(LoginMethod::Anonymous));
    assert_eq!(attempts.load(Ordering::SeqCst), 0);

    let attempts_auth = Arc::new(AtomicUsize::new(0));
    let server_auth = start_plain(make_webdav_handler(
        ServerAuth::Basic {
            user: "bob".into(),
            password: "pw".into(),
        },
        Arc::clone(&attempts_auth),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let with_creds = format!("http://bob:pw@127.0.0.1:{}/dav", server_auth.addr.port());
    let connection = manager
        .connect(Draft::new(SourceKind::Webdav, &with_creds))
        .await
        .unwrap();
    assert_eq!(connection.username(), Some("bob"));
    assert_eq!(
        connection.canonical_address(),
        format!("http://127.0.0.1:{}/dav/", server_auth.addr.port())
    );
    // Explicit draft values win over address credentials.
    let server_auth_b = start_plain(make_webdav_handler(
        ServerAuth::Basic {
            user: "carol".into(),
            password: "other".into(),
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let with_creds_b = format!("http://bob:pw@127.0.0.1:{}/dav", server_auth_b.addr.port());
    let connection = manager
        .connect(
            Draft::new(SourceKind::Webdav, &with_creds_b)
                .with_username("carol")
                .with_password("other"),
        )
        .await
        .unwrap();
    assert_eq!(connection.username(), Some("carol"));
}

#[tokio::test]
async fn implicit_scheme_tries_https_then_http_and_saves_actual_address() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let attempts = Arc::new(AtomicUsize::new(0));
    let schemes = Arc::new(Mutex::new(Vec::new()));
    let server = start_plain(make_webdav_handler(
        ServerAuth::Anonymous,
        attempts,
        schemes,
    ))
    .await;
    let (manager, db) = webdav_manager(&clock, MemorySecretStore::new(), None);
    let address = format!("127.0.0.1:{}/dav", server.addr.port());
    let connection = manager
        .connect(Draft::new(SourceKind::Webdav, &address))
        .await
        .unwrap();
    assert_eq!(
        connection.canonical_address(),
        format!("http://127.0.0.1:{}/dav/", server.addr.port())
    );
    assert!(connection.is_unencrypted());
    let source = connection.save("NAS", true, &[]).await.unwrap();
    assert!(source.address.starts_with("http://"));
    let loaded = db.get_source(source.id).unwrap().unwrap();
    assert!(loaded.address.starts_with("http://"));
}

#[tokio::test]
async fn same_host_redirect_uses_final_address() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let attempts = Arc::new(AtomicUsize::new(0));
    let server = start_plain(make_webdav_handler(
        ServerAuth::Anonymous,
        attempts,
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let (manager, _db) = webdav_manager(&clock, MemorySecretStore::new(), None);
    let address = format!("http://{}/old", server.addr);
    let connection = manager
        .connect(Draft::new(SourceKind::Webdav, &address))
        .await
        .unwrap();
    assert_eq!(
        connection.canonical_address(),
        format!("http://{}/dav/", server.addr)
    );
}

#[tokio::test]
async fn untrusted_certificate_then_trust_then_certificate_changed() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let (cert1, key1, fp1) = self_signed(vec!["localhost".into()]);
    let (cert2, key2, fp2) = self_signed(vec!["localhost".into()]);
    assert_ne!(fp1, fp2);
    let attempts = Arc::new(AtomicUsize::new(0));
    let handler = make_webdav_handler(
        ServerAuth::Anonymous,
        attempts,
        Arc::new(Mutex::new(Vec::new())),
    );
    let (server, use_second) = start_tls_dynamic(cert1, key1, cert2, key2, handler).await;
    let (manager, db) = webdav_manager(&clock, MemorySecretStore::new(), None);
    let address = format!("https://localhost:{}/dav", server.addr.port());

    let err = manager
        .connect(Draft::new(SourceKind::Webdav, &address))
        .await
        .unwrap_err();
    match err {
        SourceError::CertificateUntrusted(info) => assert_eq!(info.sha256, fp1),
        other => panic!("expected untrusted, got {other:?}"),
    }
    let trusted_draft = Draft::new(SourceKind::Webdav, &address).with_trusted_fingerprint(&fp1);
    let connection = manager.connect(trusted_draft).await.unwrap();
    assert_eq!(connection.login_method(), Some(LoginMethod::Anonymous));
    assert!(!connection.is_unencrypted());
    let source = connection.save("TLS NAS", false, &[]).await.unwrap();
    assert_eq!(source.name, "TLS NAS");
    let options = SourceOptions::from_json_str(&source.options);
    assert_eq!(options.trusted_cert_fingerprints, vec![fp1.clone()]);

    // Server swaps its certificate; the pinned connection must report changed.
    use_second.store(true, Ordering::SeqCst);
    let mut cursor = manager
        .open_folder(source.id, "", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    match err {
        SourceError::CertificateChanged {
            expected,
            presented,
        } => {
            assert_eq!(expected, vec![fp1.clone()]);
            assert_eq!(presented.sha256, fp2);
        }
        other => panic!("expected changed certificate, got {other:?}"),
    }
    let status = manager.list_sources().await.unwrap();
    assert!(matches!(
        status[0].state,
        SourceState::CertificateChanged { .. }
    ));
    // Trusting the new certificate restores browsing.
    manager.trust_certificate(source.id, &fp2).await.unwrap();
    let mut cursor = manager
        .open_folder(source.id, "", FolderQuery::default())
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    assert!(snapshot.complete);
    assert!(snapshot.entries.iter().any(|e| e.name == "hello.mkv"));
    let loaded = db.get_source(source.id).unwrap().unwrap();
    let options = SourceOptions::from_json_str(&loaded.options);
    assert_eq!(options.trusted_cert_fingerprints, vec![fp2]);
}

#[tokio::test]
async fn connect_has_total_deadline_and_cancels_promptly() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let attempts = Arc::new(AtomicUsize::new(0));
    let server = start_plain(make_webdav_handler(
        ServerAuth::Anonymous,
        attempts,
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let (manager, _db) = webdav_manager(&clock, MemorySecretStore::new(), None);
    let address = format!("http://{}/hang", server.addr);

    let cancel = CancellationToken::new();
    let manager_clone = Arc::clone(&manager);
    let address_clone = address.clone();
    let cancel_clone = cancel.clone();
    let handle = tokio::spawn(async move {
        manager_clone
            .connect_with_cancel(Draft::new(SourceKind::Webdav, &address_clone), cancel_clone)
            .await
    });
    wait_for(|| {
        if server.requests.load(Ordering::SeqCst) > 0 {
            Some(())
        } else {
            None
        }
    })
    .await;
    cancel.cancel();
    let result = tokio::time::timeout(WAIT, handle)
        .await
        .expect("connect did not stop within 1s of cancel")
        .unwrap();
    assert_eq!(result.unwrap_err(), SourceError::Cancelled);

    // Total connect deadline with fake clock.
    let server2 = start_plain(make_webdav_handler(
        ServerAuth::Anonymous,
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let address2 = format!("http://{}/hang", server2.addr);
    let clock_clone = clock.clone();
    let manager_clone = Arc::clone(&manager);
    let handle = tokio::spawn(async move {
        manager_clone
            .connect(Draft::new(SourceKind::Webdav, &address2))
            .await
    });
    wait_for(|| {
        if server2.requests.load(Ordering::SeqCst) > 0 {
            Some(())
        } else {
            None
        }
    })
    .await;
    clock_clone.advance_secs(25);
    let result = tokio::time::timeout(WAIT, handle)
        .await
        .expect("connect did not honor deadline")
        .unwrap();
    assert_eq!(result.unwrap_err(), SourceError::Offline);
}

#[tokio::test]
async fn draft_save_is_atomic_with_root_excluded_and_selected_rules() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let dir = TempDir::new("local-draft");
    std::fs::create_dir_all(dir.path.join("电影")).unwrap();
    std::fs::create_dir_all(dir.path.join("剧集")).unwrap();
    std::fs::create_dir_all(dir.path.join("照片")).unwrap();
    std::fs::write(dir.path.join("电影").join("a.mkv"), b"x").unwrap();
    let db = memory_db();
    let secrets = MemorySecretStore::new();
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let manager = SourceManager::new(
        Arc::clone(&db),
        secrets.clone(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        clock_arc,
    );
    let path = dir.path.display().to_string();
    let connection = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap();
    let selected = vec![
        FolderSelection {
            path: "电影".into(),
            kind: FolderKind::Movie,
        },
        FolderSelection {
            path: "剧集".into(),
            kind: FolderKind::Show,
        },
    ];
    let source = connection.save("本机", true, &selected).await.unwrap();
    assert_eq!(source.kind, SourceKind::Local);
    assert_eq!(source.address, path);
    assert_eq!(source.credential_ref, None);
    let rules = db.list_library_folders(source.id).unwrap();
    assert_eq!(rules.len(), 3);
    let root = rules.iter().find(|r| r.path.is_empty()).unwrap();
    assert!(!root.included);
    let movie = rules.iter().find(|r| r.path == "电影").unwrap();
    assert!(movie.included);
    assert_eq!(movie.kind, FolderKind::Movie);
    let show = rules.iter().find(|r| r.path == "剧集").unwrap();
    assert_eq!(show.kind, FolderKind::Show);
    let options = SourceOptions::from_json_str(&source.options);
    assert!(options.check_on_open);
    assert_eq!(options.login_method, Some(LoginMethod::Local));

    // A second connection sees the existing source id and save fails cleanly.
    let again = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap();
    assert_eq!(again.existing_source_id(), Some(source.id));
    let err = again.save("dup", false, &[]).await.unwrap_err();
    assert_eq!(
        err,
        SourceError::AlreadyExists {
            source_id: source.id
        }
    );

    // "先不放" only stores the root exclusion.
    let dir2 = TempDir::new("local-draft2");
    let connection2 = manager
        .connect(Draft::new(SourceKind::Local, dir2.path.to_str().unwrap()))
        .await
        .unwrap();
    let source2 = connection2.save("只看文件", false, &[]).await.unwrap();
    let rules2 = db.list_library_folders(source2.id).unwrap();
    assert_eq!(rules2.len(), 1);
    assert!(rules2[0].path.is_empty());
    assert!(!rules2[0].included);
    assert_eq!(secrets_len(&secrets), 0);
    let _ = clock;
}

fn secrets_len(store: &Arc<MemorySecretStore>) -> usize {
    store.len()
}
