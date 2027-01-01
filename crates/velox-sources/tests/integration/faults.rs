use crate::common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::webdav::*;
use common::*;
use velox_model::library::SourceKind;
use velox_sources::*;

fn manager_with_webdav(
    clock: &FakeClock,
    secrets: Arc<dyn SecretStore>,
    cache: Option<&TempDir>,
    db: Option<Arc<velox_storage::VeloxDatabase>>,
) -> (Arc<SourceManager>, Arc<velox_storage::VeloxDatabase>) {
    let db = db.unwrap_or_else(memory_db);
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
async fn password_rotation_and_keychain_failures_never_leave_dangling_refs() {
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
    let store = MemorySecretStore::new();
    let (manager, db) = manager_with_webdav(&clock, store.clone(), None, None);
    let address1 = format!("http://{}/dav", server.addr);
    let address2 = format!("http://{}/dav2", server.addr);
    let draft = Draft::new(SourceKind::Webdav, &address1)
        .with_username("alice")
        .with_password("old");
    let connection = manager.connect(draft).await.unwrap();
    let source = connection.save("NAS", false, &[]).await.unwrap();
    let first_ref = source.credential_ref.clone().unwrap();
    assert!(first_ref.starts_with(SECRET_REFERENCE_PREFIX));
    assert_eq!(store.get(&first_ref).as_deref(), Some("old"));
    assert_eq!(store.len(), 1);

    // Successful password change: new saved, DB updated, old deleted.
    let updated = manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                password: Some(Secret::new("new")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let second_ref = updated.credential_ref.clone().unwrap();
    assert_ne!(first_ref, second_ref);
    assert_eq!(store.get(&second_ref).as_deref(), Some("new"));
    assert!(store.get(&first_ref).is_none());
    assert_eq!(store.len(), 1);
    let mut cursor = manager
        .open_folder(source.id, "", FolderQuery::default())
        .await
        .unwrap();
    assert!(cursor.next().await.unwrap().unwrap().complete);

    // Keychain save fails during rotation: DB still points at the old secret.
    store.set_fail_save(Some(SecretStoreError::Unavailable));
    let err = manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                password: Some(Secret::new("new")),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err, SourceError::KeychainUnavailable);
    let unchanged = db.get_source(source.id).unwrap().unwrap();
    assert_eq!(
        unchanged.credential_ref.as_deref(),
        Some(second_ref.as_str())
    );
    assert_eq!(store.get(&second_ref).as_deref(), Some("new"));
    assert_eq!(store.len(), 1);
    store.set_fail_save(None);

    // Create a second source to force a DB duplicate failure after a new secret is saved.
    let second = manager
        .connect(
            Draft::new(SourceKind::Webdav, &address2)
                .with_username("alice")
                .with_password("old"),
        )
        .await
        .unwrap()
        .save("NAS2", false, &[])
        .await
        .unwrap();
    let ref_before = db
        .get_source(source.id)
        .unwrap()
        .unwrap()
        .credential_ref
        .unwrap();
    let entries_before = store.len();
    let err = manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                address: Some(address2.clone()),
                password: Some(Secret::new("new")),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        SourceError::AlreadyExists {
            source_id: second.id
        }
    );
    let after_failed_db = db.get_source(source.id).unwrap().unwrap();
    assert_eq!(after_failed_db.address, address1.clone() + "/");
    assert_eq!(
        after_failed_db.credential_ref.as_deref(),
        Some(ref_before.as_str())
    );
    assert_eq!(
        store.len(),
        entries_before,
        "failed DB update must delete new secret"
    );
    assert_eq!(store.get(&ref_before).as_deref(), Some("new"));

    // Deleting the old secret fails after DB update: DB points at new existing secret,
    // old one remains as an orphan removable by cleanup.
    store.set_fail_delete(Some(SecretStoreError::Unavailable));
    let rotated = manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                password: Some(Secret::new("new")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let third_ref = rotated.credential_ref.clone().unwrap();
    assert_ne!(third_ref, ref_before);
    assert_eq!(store.get(&third_ref).as_deref(), Some("new"));
    assert_eq!(store.get(&ref_before).as_deref(), Some("new"));
    store.set_fail_delete(None);
    let removed = manager.clean_orphan_secrets().await.unwrap();
    assert_eq!(removed, 1);
    assert!(store.get(&ref_before).is_none());
    assert_eq!(store.get(&third_ref).as_deref(), Some("new"));

    // Removing a source clears the DB reference first, then deletes its secret.
    manager.remove_source(source.id).await.unwrap();
    assert!(db.get_source(source.id).unwrap().is_none());
    assert!(store.get(&third_ref).is_none());
    assert_eq!(store.len(), 1); // only source2's secret remains
                                // Secret delete failure during remove does not resurrect the source; cleanup
                                // removes the orphan later.
    let second_ref = second.credential_ref.clone().unwrap();
    store.set_fail_delete(Some(SecretStoreError::Unavailable));
    manager.remove_source(second.id).await.unwrap();
    assert!(db.get_source(second.id).unwrap().is_none());
    assert!(store.get(&second_ref).is_some());
    store.set_fail_delete(None);
    assert_eq!(manager.clean_orphan_secrets().await.unwrap(), 1);
    assert_eq!(store.len(), 0);
    assert_eq!(db.list_active_credential_refs().unwrap().len(), 0);
}

#[tokio::test]
async fn save_faults_leave_no_source_or_orphan_secret() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let server = start_plain(make_webdav_handler(
        ServerAuth::AnyBasic {
            user: "alice".into(),
            passwords: vec!["pw".into()],
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let store = MemorySecretStore::new();
    let (manager, db) = manager_with_webdav(&clock, store.clone(), None, None);
    let address = format!("http://{}/dav", server.addr);
    let connection = manager
        .connect(
            Draft::new(SourceKind::Webdav, &address)
                .with_username("alice")
                .with_password("pw"),
        )
        .await
        .unwrap();
    store.set_fail_save(Some(SecretStoreError::Unavailable));
    let err = connection.save("fail", false, &[]).await.unwrap_err();
    assert_eq!(err, SourceError::KeychainUnavailable);
    assert!(db.list_sources().unwrap().is_empty());
    assert_eq!(store.len(), 0);
    store.set_fail_save(None);

    // DB failure after secret was saved cleans up the new secret.
    let err = connection
        .save(
            "fail-rules",
            false,
            &[FolderSelection {
                path: "../escape".into(),
                kind: velox_model::library::FolderKind::Movie,
            }],
        )
        .await
        .unwrap_err();
    assert!(matches!(err, SourceError::Storage(_)), "{err:?}");
    assert!(db.list_sources().unwrap().is_empty());
    assert_eq!(store.len(), 0);

    // Successful save stores secret and source; cache is removed on remove.
    let cache = TempDir::new("fault-cache");
    let (manager2, db2) =
        manager_with_webdav(&clock, store.clone(), Some(&cache), Some(db.clone()));
    let connection2 = manager2
        .connect(
            Draft::new(SourceKind::Webdav, &address)
                .with_username("alice")
                .with_password("pw"),
        )
        .await
        .unwrap();
    let source = connection2.save("ok", true, &[]).await.unwrap();
    assert_eq!(store.len(), 1);
    assert!(source.credential_ref.is_some());
    manager2.remove_source(source.id).await.unwrap();
    assert_eq!(store.len(), 0);
    assert!(db2.list_sources().unwrap().is_empty());

    // set_check_on_open preserves unknown option fields and other saved fields.
    let raw_options = r#"{"version":1,"username":"alice","login_method":"basic","custom_keep":42,"check_on_open":false}"#;
    let id = add_source(
        &db2,
        SourceKind::Webdav,
        "Opts",
        &format!("{address}/"),
        raw_options,
        None,
        &[],
    )
    .id;
    let updated = manager2.set_check_on_open(id, true).await.unwrap();
    let value: serde_json::Value = serde_json::from_str(&updated.options).unwrap();
    assert_eq!(value["custom_keep"], 42);
    assert_eq!(value["check_on_open"], true);
    assert_eq!(value["username"], "alice");
}

#[tokio::test]
async fn update_connection_validates_before_saving() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let server = start_plain(make_webdav_handler(
        ServerAuth::Basic {
            user: "alice".into(),
            password: "pw".into(),
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let store = MemorySecretStore::new();
    let (manager, db) = manager_with_webdav(&clock, store.clone(), None, None);
    let address = format!("http://{}/dav", server.addr);
    let source = manager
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
    let before_ref = db
        .get_source(source.id)
        .unwrap()
        .unwrap()
        .credential_ref
        .unwrap();

    let err = manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                password: Some(Secret::new("wrong")),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err, SourceError::WrongPassword);
    let after = db.get_source(source.id).unwrap().unwrap();
    assert_eq!(after.credential_ref.as_deref(), Some(before_ref.as_str()));
    assert_eq!(store.get(&before_ref).as_deref(), Some("pw"));
    assert_eq!(store.len(), 1);

    let err = manager
        .update_connection(
            source.id,
            ConnectionUpdate {
                address: Some("http://127.0.0.1:1/dav".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err, SourceError::Offline);
    let after = db.get_source(source.id).unwrap().unwrap();
    assert_eq!(after.address, format!("{address}/"));
    assert_eq!(after.credential_ref.as_deref(), Some(before_ref.as_str()));

    let renamed = manager.rename_source(source.id, "New Name").await.unwrap();
    assert_eq!(renamed.name, "New Name");
    assert_eq!(db.get_source(source.id).unwrap().unwrap().name, "New Name");
}

#[tokio::test]
async fn concurrent_password_change_browse_and_remove_200_random_interleavings() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let server = start_plain(make_webdav_handler(
        ServerAuth::AnyBasic {
            user: "alice".into(),
            passwords: vec!["pw1".into(), "pw2".into()],
        },
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let store = MemorySecretStore::new();
    let (manager, db) = manager_with_webdav(&clock, store.clone(), None, None);
    let address = format!("http://{}/dav/", server.addr);
    let options = SourceOptions {
        username: Some("alice".into()),
        login_method: Some(LoginMethod::Basic),
        ..Default::default()
    }
    .to_json_string();

    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    for round in 0..200usize {
        let reference = new_secret_reference();
        store.save(&reference, &Secret::new("pw1")).unwrap();
        let source_id = add_source(
            &db,
            SourceKind::Webdav,
            &format!("NAS{round}"),
            &address,
            &options,
            Some(&reference),
            &[],
        )
        .id;

        let produce = manager.clone();
        let browse = manager.clone();
        let change = manager.clone();
        let remove = manager.clone();
        let jitter = |seed: u64| (seed % 6) as usize;
        let j1 = jitter(next());
        let j2 = jitter(next());
        let j3 = jitter(next());
        let j4 = jitter(next());
        let mut handles = Vec::new();
        handles.push(tokio::spawn(async move {
            for _ in 0..j1 {
                tokio::task::yield_now().await;
            }
            if let Ok(mut cursor) = browse
                .open_folder(source_id, "", FolderQuery::default())
                .await
            {
                let _ = cursor.next().await;
            }
        }));
        handles.push(tokio::spawn(async move {
            for _ in 0..j2 {
                tokio::task::yield_now().await;
            }
            if let Ok(mut summarizer) = produce.summarize(source_id, vec![String::new()]).await {
                let _ = summarizer.next().await;
            }
        }));
        handles.push(tokio::spawn(async move {
            for _ in 0..j3 {
                tokio::task::yield_now().await;
            }
            let _ = change
                .update_connection(
                    source_id,
                    ConnectionUpdate {
                        password: Some(Secret::new("pw2")),
                        ..Default::default()
                    },
                )
                .await;
        }));
        handles.push(tokio::spawn(async move {
            for _ in 0..j4 {
                tokio::task::yield_now().await;
            }
            let _ = remove.remove_source(source_id).await;
        }));
        let join_all = async {
            for handle in handles {
                let _ = handle.await;
            }
        };
        tokio::time::timeout(WAIT, join_all)
            .await
            .expect("concurrent round did not deadlock");
        assert!(db.get_source(source_id).unwrap().is_none());
        manager.clean_orphan_secrets().await.unwrap();
        let active = db.list_active_credential_refs().unwrap();
        let keys = store.keys();
        let active_set: std::collections::HashSet<&str> =
            active.iter().map(String::as_str).collect();
        for key in &keys {
            assert!(active_set.contains(key.as_str()), "orphan secret {key}");
        }
        for reference in &active {
            assert!(keys.contains(reference), "dangling db ref {reference}");
        }
    }
    assert!(db.list_active_credential_refs().unwrap().is_empty());
    assert_eq!(store.len(), 0);
}

#[tokio::test]
async fn webdav_50_concurrent_wrong_password_operations_send_one_login() {
    let _limit = time_limit();
    let clock = FakeClock::new(1_700_000_000);
    let attempts = Arc::new(AtomicUsize::new(0));
    let server = start_plain(make_webdav_handler(
        ServerAuth::Basic {
            user: "alice".into(),
            password: "right".into(),
        },
        Arc::clone(&attempts),
        Arc::new(Mutex::new(Vec::new())),
    ))
    .await;
    let store = MemorySecretStore::new();
    let reference = new_secret_reference();
    store.save(&reference, &Secret::new("wrong")).unwrap();
    let (manager, db) = manager_with_webdav(&clock, store, None, None);
    let address = format!("http://{}/dav/", server.addr);
    let options = SourceOptions {
        username: Some("alice".into()),
        login_method: Some(LoginMethod::Basic),
        ..Default::default()
    }
    .to_json_string();
    let id = add_source(
        &db,
        SourceKind::Webdav,
        "Wrong",
        &address,
        &options,
        Some(&reference),
        &[],
    )
    .id;
    let mut handles = Vec::new();
    for _ in 0..50 {
        let manager = manager.clone();
        handles.push(tokio::spawn(async move {
            let mut cursor = manager.open_folder(id, "", FolderQuery::default()).await?;
            let error = match cursor.next().await {
                Some(Err(error)) => error,
                other => panic!("expected error, got {other:?}"),
            };
            Err::<(), _>(error)
        }));
    }
    for handle in handles {
        let err = handle.await.unwrap().err().unwrap();
        assert_eq!(err, SourceError::WrongPassword);
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert!(matches!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::WrongPassword
    ));
}
