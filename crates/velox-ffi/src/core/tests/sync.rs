//! The sync interface over two cores, with records carried between them by
//! hand. The merge rules have their tests in `velox-storage`.

use velox_model::library::{ScannedFile, SourceInput, SourceKind};

use super::*;

#[derive(Clone, Default)]
struct Calls {
    pending: Arc<AtomicUsize>,
    credentials: Arc<AtomicUsize>,
    settings: Arc<Mutex<Vec<String>>>,
}

impl FfiSyncListener for Calls {
    fn on_pending_changes(&self) {
        self.pending.fetch_add(1, Ordering::SeqCst);
    }
    fn on_settings_changed(&self, names: Vec<String>) {
        self.settings.lock().unwrap().extend(names);
    }
    fn on_credentials_changed(&self) {
        self.credentials.fetch_add(1, Ordering::SeqCst);
    }
}

impl Calls {
    fn pending(&self) -> usize {
        self.pending.load(Ordering::SeqCst)
    }
}

/// Sends everything `from` has waiting and hands it to `to`.
async fn carry(from: &FfiSync, to: &FfiSync) -> FfiSyncOutcome {
    let mut stored = Vec::new();
    let mut sent = Vec::new();
    for name in from.pending_record_names().await.unwrap() {
        let record = from.record(name.clone()).await.unwrap().unwrap();
        let tag = format!("tag {}", record.revision).into_bytes();
        sent.push(FfiSentRecord {
            name: name.clone(),
            revision: record.revision,
            server_tag: tag.clone(),
            server_modified_ms: record.modified_ms,
        });
        stored.push(FfiStoredRecord {
            name,
            kind: record.kind,
            content: record.content,
            modified_ms: record.modified_ms,
            device_id: record.device_id,
            deleted: record.deleted,
            server_tag: tag,
            server_modified_ms: record.modified_ms,
        });
    }
    from.sent(sent).await.unwrap();
    to.received(stored).await.unwrap()
}

fn add_share(core: &FfiCore) -> u64 {
    core.shared
        .db
        .create_source(&SourceInput {
            kind: SourceKind::Smb,
            name: "share".into(),
            address: "smb://example.invalid/share".into(),
            options: "{}".into(),
            credential_ref: Some("local-share".into()),
        })
        .unwrap()
        .id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_arrives_asks_for_its_password_and_leaves_again() {
    let (first, second) = (App::new(), App::new());
    let (a, b) = (first.open().await, second.open().await);
    let calls = Calls::default();
    b.sync().set_listener(Some(Box::new(calls.clone())));
    // Delivered once listening starts; the credentials are noted before.
    until("the listener", || calls.pending() == 1).await;
    first
        .secrets
        .save("local-share".into(), "secret".into())
        .unwrap();
    let source = add_share(&a);
    a.sync()
        .set_setting("speed".into(), Some("1.5".into()))
        .await
        .unwrap();

    let outcome = carry(&a.sync(), &b.sync()).await;

    assert_eq!(outcome.sources_added.len(), 1);
    let copy = outcome.sources_added[0];
    assert_eq!(outcome.password_needed, vec![copy]);
    until("the events", || {
        second.events.library_changes() > 0
            && second
                .events
                .seen
                .lock()
                .unwrap()
                .iter()
                .any(|seen| matches!(seen, Seen::Source(status) if status.source_id == copy))
            && calls.credentials.load(Ordering::SeqCst) == 1
            && *calls.settings.lock().unwrap() == ["speed"]
    })
    .await;
    assert_eq!(b.sync().settings().await.unwrap()[0].value, "1.5");

    // The keychain brings the password under the reference the core named.
    let credential = b.sync().source_credentials().await.unwrap().remove(0);
    assert!(credential.password_needed);
    let reference = credential.credential_ref.unwrap();
    assert_eq!(reference, format!("sync-{}", credential.uuid));
    second
        .secrets
        .save(reference.clone(), "secret".into())
        .unwrap();
    assert!(!b.sync().source_credentials().await.unwrap()[0].password_needed);

    a.sources().remove(source).await.unwrap();
    let outcome = carry(&a.sync(), &b.sync()).await;
    assert_eq!(outcome.sources_removed, vec![copy]);
    assert!(b.shared.db.list_sources().unwrap().is_empty());
    assert!(second.secrets.load(reference).unwrap().is_none());
    assert!(b.sync().source_credentials().await.unwrap().is_empty());
    a.shared.close();
    b.shared.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn positions_saved_while_playing_are_announced_seldom() {
    let app = App::new();
    let core = app.open().await;
    let source = add_share(&core);
    let db = Arc::clone(&core.shared.db);
    let scan = db.begin_scan(source).unwrap();
    db.write_scan_batch(
        scan.id,
        &[ScannedFile {
            locator: "a.mkv".into(),
            size_bytes: 1,
            modified_at_epoch_sec: None,
            etag: None,
        }],
    )
    .unwrap();
    db.finish_scan(scan.id, true, &[]).unwrap();
    let file = db.list_folder(source, "").unwrap()[0].file_id;

    core.shared
        .sync
        .set_routine_interval(Duration::from_secs(3_600));
    let calls = Calls::default();
    core.sync().set_listener(Some(Box::new(calls.clone())));
    until("what already waited", || calls.pending() == 1).await;

    let settle = || tokio::time::sleep(Duration::from_millis(100));
    for position in [70_000, 80_000] {
        db.save_playing_position(file, position, 600_000, 1_700_000_000)
            .unwrap();
    }
    settle().await;
    assert_eq!(calls.pending(), 1, "held back while playing");
    core.sync().flush().await.unwrap();
    until("the flush", || calls.pending() == 2).await;

    db.save_playing_position(file, 90_000, 600_000, 1_700_000_001)
        .unwrap();
    settle().await;
    assert_eq!(calls.pending(), 2);
    db.sync_flush();
    until("pausing", || calls.pending() == 3).await;

    db.save_play_state(file, 95_000, 600_000, false, 1_700_000_002)
        .unwrap();
    until("another change", || calls.pending() == 4).await;

    core.sync().set_listener(None);
    db.save_play_state(file, 99_000, 600_000, false, 1_700_000_003)
        .unwrap();
    settle().await;
    assert_eq!(calls.pending(), 4);
    core.shared.close();
    assert!(core.sync().pending_record_names().await.is_err());
}
