//! The whole journey: connect, browse, save, scan, change the password, go
//! offline and remove.

use super::*;
use crate::library::FfiFolderKind;

fn movies() -> Vec<FfiFolderSelection> {
    vec![FfiFolderSelection {
        path: "Movies".into(),
        kind: FfiFolderKind::Movie,
    }]
}

async fn save(core: &FfiCore, draft: FfiSourceDraft, check_on_open: bool) -> FfiSourceInfo {
    let connection = core.sources().start_connect(draft).result().await.unwrap();
    connection
        .save("Server".into(), check_on_open, movies())
        .await
        .unwrap()
}

fn password_update(password: &str) -> FfiConnectionUpdate {
    FfiConnectionUpdate {
        address: None,
        username: None,
        password: Some(password.into()),
        clear_password: false,
        domain: None,
        trusted_certificate: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn webdav_source_from_connect_to_remove() {
    let app = App::new();
    let server = Server::start().await;
    let core = app.open().await;
    let sources = core.sources();

    let refused = sources.start_connect(server.draft("nope")).result().await;
    assert!(matches!(refused, Err(FfiSourceError::WrongPassword)));
    assert!(app.secrets.values.lock().unwrap().is_empty());

    let attempt = sources.start_connect(server.draft("first"));
    let connection = attempt.result().await.unwrap();
    assert!(attempt.result().await.is_ok(), "the answer stays available");
    let info = connection.info();
    assert!(info.unencrypted);
    assert_eq!(info.existing_source_id, None);
    assert_eq!(info.suggested_name.as_deref(), Some("dav"));

    let suggestions = connection.suggest_folders(None).await.unwrap();
    assert!(suggestions.items.iter().any(|item| item.path == "Movies"));
    let root = last_snapshot(&connection.open_folder(String::new(), by_name(), false)).await;
    assert_eq!(names(&root), ["Movies", "Notes"]);
    let counts = connection.summarize(vec!["Movies".into()]);
    assert_eq!(counts.next().await.unwrap().unwrap().video_count, 2);
    assert!(counts.next().await.unwrap().is_none());

    let source = connection
        .save("Server".into(), true, movies())
        .await
        .unwrap();
    until("first scan", || app.events.finished_scans() >= 1).await;
    assert!(
        matches!(
            app.events.scans().iter().find(|phase| phase.is_final()),
            Some(FfiScanPhase::Completed {
                added: 2,
                metadata: FfiMetadataStatus::NotConfigured,
                ..
            })
        ),
        "{:?}",
        app.events.scans()
    );
    assert_eq!(library_total(&core).await, 2);
    until("library event", || app.events.library_changes() > 0).await;

    let listed = sources.list().await.unwrap().remove(0);
    assert_eq!(listed.id, source.id);
    assert_eq!(listed.library_item_count, 2);
    assert_eq!(listed.state, FfiSourceState::Online);
    assert_eq!(listed.username.as_deref(), Some("viewer"));
    assert!(listed.check_on_open);
    assert!(listed.last_scan_at_epoch_sec.is_some());
    assert!(!format!("{listed:?}").contains("first"));

    let again = sources
        .start_connect(server.draft("first"))
        .result()
        .await
        .unwrap();
    assert_eq!(again.info().existing_source_id, Some(source.id));
    assert!(matches!(
        again.save("Twice".into(), false, Vec::new()).await,
        Err(FfiSourceError::AlreadyExists { source_id }) if source_id == source.id
    ));

    // The server's password changes.
    *server.password.lock().unwrap() = "second".into();
    let check = sources.check(source.id, None).await;
    assert!(
        matches!(check, Err(FfiSourceError::WrongPassword)),
        "{check:?}"
    );
    until("wrong password status", || {
        app.events.saw_state(&FfiSourceState::WrongPassword)
    })
    .await;
    let rejected = sources
        .update_connection(source.id, password_update("third"), None)
        .await;
    assert_eq!(rejected, Err(FfiSourceError::WrongPassword));
    let stored: Vec<String> = app
        .secrets
        .values
        .lock()
        .unwrap()
        .values()
        .cloned()
        .collect();
    assert_eq!(stored, ["first"]);
    sources
        .update_connection(source.id, password_update("second"), None)
        .await
        .unwrap();
    assert_eq!(
        sources.check(source.id, None).await.unwrap().state,
        FfiSourceState::Online
    );

    // Offline browsing shows what was read last.
    let open = |path: &str| sources.open_folder(source.id, path.into(), by_name(), false);
    assert_eq!(last_snapshot(&open("Movies")).await.entries.len(), 2);
    until("listing cached", || {
        // The cache is written just after the listing is delivered.
        std::fs::read_dir(app.dir.join("cache")).is_ok_and(|mut dir| dir.next().is_some())
    })
    .await;
    server.server.stop().await;
    let offline = last_snapshot(&open("Movies")).await;
    assert!(offline.stale);
    assert_eq!(offline.refresh_problem, Some(FfiRefreshProblem::Offline));
    assert_eq!(offline.entries.len(), 2);

    sources.rename(source.id, "Renamed".into()).await.unwrap();
    assert_eq!(sources.list().await.unwrap()[0].name, "Renamed");
    sources.remove(source.id).await.unwrap();
    assert!(sources.list().await.unwrap().is_empty());
    assert!(core.scan_states().is_empty());
    assert_eq!(library_total(&core).await, 0);
    assert!(app.secrets.values.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scans_start_by_themselves_only_when_due_and_in_front() {
    let app = App::new();
    let server = Server::start().await;
    let core = app.open().await;
    let source = save(&core, server.draft("first"), true).await;
    until("first scan", || app.events.finished_scans() == 1).await;
    core.shutdown();

    // Scanned moments ago: coming online again starts nothing.
    let app_events = Recorder::default();
    let app = App {
        events: app_events,
        dir: app.dir.clone(),
        secrets: app.secrets.clone(),
        roots: app.roots.clone(),
    };
    let core = app.open().await;
    until("online", || app.events.saw_state(&FfiSourceState::Online)).await;
    scan::consider_auto(Arc::clone(&core.shared), source.id).await;
    assert!(core.scan_states().is_empty());
    core.shutdown();

    // Due, but in the background.
    let core = app.open_rescanning_after(Duration::ZERO).await;
    core.set_foreground(false);
    // Waits out a scan that may have started before going to the background.
    until("idle", || core.shared.scans.is_idle()).await;
    let before = app.events.finished_scans();
    scan::consider_auto(Arc::clone(&core.shared), source.id).await;
    assert!(core.shared.scans.is_idle());
    assert_eq!(app.events.finished_scans(), before);

    core.set_foreground(true);
    until("automatic scan", || app.events.finished_scans() > before).await;
    assert!(matches!(
        core.scan_states()[0].phase,
        FfiScanPhase::Completed { added: 0, .. }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_folder_with_an_opaque_address() {
    let app = App::new();
    app.local_folder(
        "bookmark:1",
        "Films",
        &[
            "Test Clip Gamma (2018).mkv",
            "Sub/Test Clip Delta (2020).mp4",
        ],
    );
    let core = app.open().await;
    let sources = core.sources();
    let connection = sources
        .start_connect(draft(FfiSourceKind::Local, "bookmark:1"))
        .result()
        .await
        .unwrap();
    let info = connection.info();
    assert_eq!(info.canonical_address, "bookmark:1");
    assert_eq!(info.suggested_name.as_deref(), Some("Films"));
    assert!(!info.unencrypted);
    let suggestions = connection.suggest_folders(None).await.unwrap();
    assert!(suggestions
        .items
        .iter()
        .all(|item| item.name != "bookmark:1"));

    // Everything: the root selection.
    let source = connection
        .save(
            "Films".into(),
            false,
            vec![FfiFolderSelection {
                path: String::new(),
                kind: FfiFolderKind::Auto,
            }],
        )
        .await
        .unwrap();
    until("scan", || app.events.finished_scans() == 1).await;
    assert_eq!(library_total(&core).await, 2);
    // The app tells a first scan from a later one by this.
    let stored = core.library().list_sources().await.unwrap();
    assert!(stored.iter().all(|source| source.first_scan_done));
    let listing =
        last_snapshot(&sources.open_folder(source.id, String::new(), by_name(), false)).await;
    assert_eq!(names(&listing), ["Sub", "Test Clip Gamma (2018).mkv"]);
    assert!(listing.entries[1].file_id.is_some());

    // One folder, scanned on request.
    video(&app.dir.join("Films/Sub/Test Clip Epsilon (2022).mkv"));
    core.start_scan(source.id, Some("Sub".into())).unwrap();
    until("folder scan", || app.events.finished_scans() == 2).await;
    assert_eq!(library_total(&core).await, 3);

    drop(connection);
    sources.remove(source.id).await.unwrap();
    until("every grant returned", || {
        app.roots.granted.load(Ordering::SeqCst) == app.roots.released.load(Ordering::SeqCst)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn listed_item_count_covers_movies_and_shows_of_one_source() {
    let app = App::new();
    app.local_folder(
        "bookmark:1",
        "First",
        &[
            "Movies/Test Clip Alpha (2019).mkv",
            "Movies/Test Clip Beta (2021).mkv",
            "Movies/Test Clip Gamma (2018).mkv",
        ],
    );
    let series = app.dir.join("First/Shows/Test Series");
    std::fs::create_dir_all(&series).unwrap();
    std::fs::write(
        series.join("tvshow.nfo"),
        "<tvshow><title>Test Series</title></tvshow>",
    )
    .unwrap();
    for episode in ["Test Series S01E01.mkv", "Test Series S01E02.mkv"] {
        let file = std::fs::File::create(series.join(episode)).unwrap();
        file.set_len(4 * 1024 * 1024).unwrap();
    }
    app.local_folder("bookmark:2", "Second", &["Test Clip Delta (2020).mkv"]);
    app.local_folder("bookmark:3", "Third", &[]);
    std::fs::create_dir_all(app.dir.join("Third")).unwrap();
    let core = app.open().await;

    let folder = |path: &str, kind| FfiFolderSelection {
        path: path.into(),
        kind,
    };
    for (address, selections) in [
        (
            "bookmark:1",
            vec![
                folder("Movies", FfiFolderKind::Movie),
                folder("Shows", FfiFolderKind::Show),
            ],
        ),
        ("bookmark:2", vec![folder("", FfiFolderKind::Movie)]),
        ("bookmark:3", Vec::new()),
    ] {
        core.sources()
            .start_connect(draft(FfiSourceKind::Local, address))
            .result()
            .await
            .unwrap()
            .save(address.into(), false, selections)
            .await
            .unwrap();
    }
    until("both scans", || app.events.finished_scans() == 2).await;

    let counts: HashMap<String, u64> = core
        .sources()
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|source| (source.name, source.library_item_count))
        .collect();
    // Three movies and one show of two episodes; the others are not mixed in.
    assert_eq!(counts["bookmark:1"], 4);
    assert_eq!(counts["bookmark:2"], 1);
    assert_eq!(counts["bookmark:3"], 0);
    assert_eq!(library_total(&core).await, 5);
}
