use super::*;

#[test]
fn in_memory_database_works_with_read_and_write_connections() {
    let _serial = serial_test_guard();
    let db = VeloxDatabase::open(":memory:").expect("open memory");
    let source = create_source(&db, "memory-source");
    let (_, movie) = add_movie(&db, source.id, "memory.mkv", "Memory Movie", Some(7101));
    db.set_movie_progress(movie.id, 90_000, 600_000, 10)
        .expect("progress");
    assert_eq!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        90_000
    );
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .total,
        1
    );
}

#[test]
fn source_crud_listing_and_reordering() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let first = db
        .create_source(&source_input("first", SourceKind::Local))
        .expect("first");
    let second = db
        .create_source(&source_input("second", SourceKind::Smb))
        .expect("second");
    let third = db
        .create_source(&source_input("third", SourceKind::Webdav))
        .expect("third");
    assert_eq!(
        db.list_sources()
            .expect("list")
            .iter()
            .map(|source| source.id)
            .collect::<Vec<_>>(),
        vec![first.id, second.id, third.id]
    );
    let updated_input = SourceInput {
        kind: SourceKind::Jellyfin,
        name: "second-renamed".to_string(),
        address: "https://media.example.invalid".to_string(),
        options: "tls=true".to_string(),
        credential_ref: Some("keychain:jellyfin-main".to_string()),
    };
    let updated = db.update_source(second.id, &updated_input).expect("update");
    assert_eq!(updated.kind, SourceKind::Jellyfin);
    assert_eq!(updated.name, "second-renamed");
    assert_eq!(updated.options, "tls=true");
    assert_eq!(
        updated.credential_ref.as_deref(),
        Some("keychain:jellyfin-main")
    );
    db.reorder_sources(&[third.id, first.id]).expect("reorder");
    assert_eq!(
        db.list_sources()
            .expect("list")
            .iter()
            .map(|source| source.id)
            .collect::<Vec<_>>(),
        vec![third.id, first.id, second.id]
    );
    assert!(db.delete_source(third.id).expect("delete"));
    assert!(db.get_source(third.id).expect("get deleted").is_none());
}

#[test]
fn multiple_versions_share_progress_and_survive_one_version_missing() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "version-a");
    let source_b = create_source(db, "version-b");
    let batch_a = scan_files(
        db,
        source_a.id,
        &[scanned(
            "version-a.mkv",
            file_meta_video(100, 1920, 1080, HdrFormat::Sdr),
        )],
    );
    let movie = db
        .test_write_movie_scrape(
            &[batch_a.new_file_ids[0]],
            &movie_scrape("Two Versions", Some(7301)),
        )
        .expect("movie a");
    let batch_b = scan_files(
        db,
        source_b.id,
        &[scanned(
            "version-b.mkv",
            file_meta_video(200, 3840, 2160, HdrFormat::Hdr10),
        )],
    );
    let same = db
        .test_write_movie_scrape(
            &[batch_b.new_file_ids[0]],
            &movie_scrape("Two Versions", Some(7301)),
        )
        .expect("movie b");
    assert_eq!(same.id, movie.id);
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 2);
    assert!(detail
        .versions
        .iter()
        .any(|version| version.file.source_id == source_a.id));
    assert!(detail
        .versions
        .iter()
        .any(|version| version.file.source_id == source_b.id));

    db.set_movie_progress(movie.id, 240_000, 600_000, 50)
        .expect("progress");
    let session = db.begin_scan(source_a.id).expect("scan a empty");
    db.finish_scan(session.id, true, &[]).expect("finish a");
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie still present");
    assert_eq!(detail.versions.len(), 1);
    assert!(detail.versions.iter().all(|version| version.available));
    assert_eq!(detail.progress.expect("progress kept").position_ms, 240_000);
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 1);
}

#[test]
fn scrape_with_external_id_reuses_auto_linked_movie() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a1-source");
    let batch = scan_files(db, source.id, &[scanned("cut.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let offline = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("Offline Cut", None))
        .expect("offline scrape");
    assert_eq!(offline.match_status, MatchStatus::Unmatched);
    db.set_movie_progress(offline.id, 150_000, 600_000, 10)
        .expect("offline progress");
    let online = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("Online Matched", Some(9001)))
        .expect("online scrape");
    assert_eq!(online.id, offline.id);
    assert_eq!(online.title, "Online Matched");
    assert_eq!(online.tmdb_id, Some(9001));
    assert_eq!(online.match_status, MatchStatus::Auto);
    assert_eq!(
        db.get_movie_progress(offline.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        150_000
    );

    let show_offline = db
        .test_write_show_scrape(&show_scrape("Fictional Series", None))
        .expect("offline show");
    let show_online = db
        .test_write_show_scrape(&show_scrape("Fictional Series", Some(9100)))
        .expect("online show");
    assert_eq!(show_online.id, show_offline.id);
    assert_eq!(show_online.tmdb_id, Some(9100));
}

#[test]
fn progress_follows_file_between_movies_and_episodes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a2-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("x.mkv", file_meta(100)),
            scanned("y.mkv", file_meta(200)),
            scanned("z.mkv", file_meta(300)),
            scanned("auto.mkv", file_meta(400)),
            scanned("move.mkv", file_meta(500)),
        ],
    );
    let file_x = batch.new_file_ids[0];
    let file_y = batch.new_file_ids[1];
    let file_z = batch.new_file_ids[2];
    let file_auto = batch.new_file_ids[3];
    let file_move = batch.new_file_ids[4];

    let mut scrape_x = movie_scrape("Movie X", Some(9201));
    scrape_x.people = vec![CreditInput {
        name: "Wren Calder".to_string(),
        tmdb_id: Some(7001),
        role: "cast".to_string(),
        department: None,
        character: None,
        order: 1,
    }];
    scrape_x.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/x-poster".to_string()),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 100,
        last_used_at_epoch_sec: None,
    }];
    let movie_x = db.test_write_movie_scrape(&[file_x], &scrape_x).expect("x");
    let movie_y = db
        .test_write_movie_scrape(&[file_y], &movie_scrape("Movie Y", Some(9202)))
        .expect("y");
    db.set_movie_progress(movie_x.id, 120_000, 600_000, 100)
        .expect("x progress");
    db.mark_movie_watched(movie_x.id, true).expect("x watched");
    db.set_movie_progress(movie_y.id, 240_000, 600_000, 200)
        .expect("y progress later");

    db.manual_match_movie(file_x, movie_y.id)
        .expect("move file x to y");
    assert!(db.get_movie(movie_x.id).expect("get old").is_none());
    let merged = db
        .get_movie_progress(movie_y.id)
        .expect("progress")
        .expect("row");
    assert_eq!(merged.position_ms, 240_000);
    assert!(merged.watched);
    assert_eq!(
        db.list_images(MediaRef::Movie(movie_x.id))
            .expect("images")
            .len(),
        0
    );
    let old_credits: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM credits WHERE media_type = 'movie' AND media_id = ?1",
            params![movie_x.id as i64],
            |row| row.get(0),
        )
        .expect("credits");
    assert_eq!(old_credits, 0);

    // Automatic re-identification with a conflicting external id moves the link too.
    let auto_movie = db
        .test_write_movie_scrape(&[file_auto], &movie_scrape("Auto Movie", Some(9206)))
        .expect("auto movie");
    db.set_movie_progress(auto_movie.id, 240_000, 600_000, 250)
        .expect("auto progress");
    let mut conflict = movie_scrape("Different Identity", Some(9203));
    conflict.runtime_ms = Some(500_000);
    let new_movie = db
        .test_write_movie_scrape(&[file_auto], &conflict)
        .expect("conflict scrape");
    assert_ne!(new_movie.id, auto_movie.id);
    assert!(db
        .get_movie(auto_movie.id)
        .expect("old auto gone")
        .is_none());
    let new_progress = db
        .get_movie_progress(new_movie.id)
        .expect("progress")
        .expect("row")
        .position_ms;
    assert_eq!(new_progress, 240_000);
    // Movie Y still has file_y, so it is not deleted.
    assert!(db.get_movie(movie_y.id).expect("y remains").is_some());

    // When the destination has no progress, the old progress is used directly.
    let movie_move = db
        .test_write_movie_scrape(&[file_move], &movie_scrape("Movie Move", Some(9204)))
        .expect("move source");
    db.set_movie_progress(movie_move.id, 180_000, 600_000, 300)
        .expect("move progress");
    let target = db
        .test_write_movie_scrape(&[], &movie_scrape("Target No Progress", Some(9205)))
        .expect("target");
    db.manual_match_movie(file_move, target.id)
        .expect("move file");
    assert!(db.get_movie(movie_move.id).expect("old gone").is_none());
    assert_eq!(
        db.get_movie_progress(target.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        180_000
    );

    // Episodes follow the same rule.
    let show = db
        .test_write_show_scrape(&show_scrape("A2 Show", Some(9300)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[file_z]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[]);
    db.set_episode_progress(ep1.id, 90_000, 2_400_000, 400)
        .expect("ep1 progress");
    db.manual_match_episode(file_z, ep2.id)
        .expect("move episode file");
    assert!(db.get_episode(ep1.id).expect("old ep").is_none());
    assert_eq!(
        db.get_episode_progress(ep2.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        90_000
    );
}

#[test]
fn scrape_without_external_ids_keeps_existing_metadata() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a3-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("movie.mkv", file_meta(100)),
            scanned("ep.mkv", file_meta(100)),
        ],
    );
    let mut full = movie_scrape("Matched Title", Some(9401));
    full.overview = Some("Original overview".to_string());
    full.rating = Some(8.4);
    let movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &full)
        .expect("full scrape");
    let mut bare = movie_scrape("Filename Guess", None);
    bare.overview = None;
    bare.rating = None;
    let after = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &bare)
        .expect("bare scrape");
    assert_eq!(after.id, movie.id);
    assert_eq!(after.title, "Matched Title");
    assert_eq!(after.tmdb_id, Some(9401));
    assert_eq!(after.overview.as_deref(), Some("Original overview"));
    assert_eq!(after.rating, Some(8.4));
    assert_eq!(after.match_status, MatchStatus::Auto);

    let mut show_full = show_scrape("Matched Show", Some(9402));
    show_full.overview = Some("Show overview".to_string());
    let show = db.test_write_show_scrape(&show_full).expect("show full");
    let mut show_bare = show_scrape("Matched Show", None);
    show_bare.overview = None;
    show_bare.rating = None;
    let show_after = db.test_write_show_scrape(&show_bare).expect("show bare");
    assert_eq!(show_after.id, show.id);
    assert_eq!(show_after.tmdb_id, Some(9402));
    assert_eq!(show_after.overview.as_deref(), Some("Show overview"));

    let season = db
        .write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 1,
                title: Some("Arrival".to_string()),
                overview: Some("Season overview".to_string()),
                images: Vec::new(),
            },
        )
        .expect("season");
    let season_after = db
        .write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 1,
                title: None,
                overview: Some("   ".to_string()),
                images: Vec::new(),
            },
        )
        .expect("season empty");
    assert_eq!(season_after.id, season.id);
    assert_eq!(season_after.title.as_deref(), Some("Arrival"));
    assert_eq!(season_after.overview.as_deref(), Some("Season overview"));

    let mut ep_full = episode_scrape(1, "Full Episode", Some(9403));
    ep_full.overview = Some("Episode overview".to_string());
    ep_full.rating = Some(9.0);
    let ep = test_write_episode_scrape(db, show.id, 1, &ep_full, &[batch.new_file_ids[1]])
        .expect("ep full");
    let mut ep_bare = episode_scrape(1, "Bare Episode", None);
    ep_bare.overview = None;
    ep_bare.rating = None;
    let ep_after = test_write_episode_scrape(db, show.id, 1, &ep_bare, &[batch.new_file_ids[1]])
        .expect("ep bare");
    assert_eq!(ep_after.id, ep.id);
    assert_eq!(ep_after.title, "Full Episode");
    assert_eq!(ep_after.tmdb_id, Some(9403));
    assert_eq!(ep_after.overview.as_deref(), Some("Episode overview"));
    assert_eq!(ep_after.rating, Some(9.0));
    assert_eq!(ep_after.match_status, MatchStatus::Auto);
}

#[test]
fn manual_match_allows_matching_id_updates_and_rejects_other_ids() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a4-source");
    let batch = scan_files(db, source.id, &[scanned("manual.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let movie = db
        .write_movie_match(
            &[file_id],
            &movie_scrape("Original", Some(9501)),
            MatchOrigin::Manual,
        )
        .expect("movie")
        .item
        .expect("movie item");
    assert_eq!(movie.match_status, MatchStatus::Manual);
    let mut updated = movie_scrape("Localized Title", Some(9501));
    updated.overview = Some("Localized overview".to_string());
    updated.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/new-poster".to_string()),
        local_path: None,
        width: Some(300),
        height: Some(450),
        size_bytes: 100,
        last_used_at_epoch_sec: None,
    }];
    let same_id = db
        .write_movie_match(&[file_id], &updated, MatchOrigin::Auto)
        .expect("same id update")
        .item
        .expect("refreshed");
    assert_eq!(same_id.id, movie.id);
    assert_eq!(same_id.title, "Localized Title");
    assert_eq!(same_id.overview.as_deref(), Some("Localized overview"));
    assert_eq!(same_id.match_status, MatchStatus::Manual);
    assert_eq!(
        db.list_images(MediaRef::Movie(movie.id))
            .expect("images")
            .len(),
        1
    );
    let mut no_id = movie_scrape("No Id Attempt", None);
    no_id.overview = Some("Should not apply".to_string());
    let rejected_no_id = db
        .write_movie_match(&[file_id], &no_id, MatchOrigin::Auto)
        .expect("no id rejected");
    assert!(rejected_no_id.item.is_none());
    assert_eq!(rejected_no_id.skipped, vec![file_id]);
    let stored = db.get_movie(movie.id).expect("movie").expect("row");
    assert_eq!(stored.title, "Localized Title");
    let different = movie_scrape("Different Id", Some(9999));
    let rejected_diff = db
        .write_movie_match(&[file_id], &different, MatchOrigin::Auto)
        .expect("different id skipped");
    assert!(rejected_diff.item.is_none());
    let stored = db.get_movie(movie.id).expect("movie").expect("row");
    assert_eq!(stored.title, "Localized Title");
}

#[test]
fn registered_file_progress_and_continue_watching() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a5-source");
    let registered_id = db
        .register_file(source.id, "home-video.mkv")
        .expect("register");
    let other = scan_files(db, source.id, &[scanned("other.mkv", file_meta(100))]);
    let missing: Option<i64> = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
            params![registered_id as i64],
            |row| row.get(0),
        )
        .expect("missing row");
    assert!(missing.is_none());

    db.set_file_progress(registered_id, 120_000, 600_000, 10)
        .expect("file progress");
    assert_eq!(
        db.get_file_progress(registered_id)
            .expect("progress")
            .expect("row")
            .position_ms,
        120_000
    );
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .any(|item| item.file.as_ref().map(|file| file.id) == Some(registered_id)));
    db.mark_file_watched(registered_id, true)
        .expect("file watched");
    assert!(
        db.get_file_progress(registered_id)
            .expect("progress")
            .expect("row")
            .watched
    );
    db.mark_file_watched(registered_id, false)
        .expect("file unwatched");

    // Once seen in a scan and matched, file progress moves to the movie.
    let seen = scan_files(
        db,
        source.id,
        &[
            scanned("home-video.mkv", file_meta(500)),
            scanned("other.mkv", file_meta(100)),
        ],
    );
    assert_eq!(seen.new_file_ids, vec![registered_id]);
    assert!(seen.changed_file_ids.is_empty());
    db.set_file_progress(registered_id, 150_000, 600_000, 20)
        .expect("progress again");
    let movie = db
        .test_write_movie_scrape(&[registered_id], &movie_scrape("Home Video", Some(9601)))
        .expect("match");
    assert_eq!(
        db.get_file_progress(registered_id)
            .expect("file")
            .expect("state kept")
            .position_ms,
        150_000
    );
    assert_eq!(
        db.get_movie_progress(movie.id)
            .expect("movie progress")
            .expect("row")
            .position_ms,
        150_000
    );
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .any(|item| item.movie.as_ref().map(|m| m.id) == Some(movie.id)));
    assert!(items.iter().all(|item| item.file.is_none()));

    // After being seen once, the registered file can be marked missing.
    let second_source = create_source(db, "a5-source-2");
    let file_id = db
        .register_file(second_source.id, "later.mkv")
        .expect("reg 2");
    db.set_file_progress(file_id, 90_000, 600_000, 30)
        .expect("p2");
    let s1 = db.begin_scan(second_source.id).expect("begin 1");
    db.write_scan_batch(s1.id, &[scanned("other.mkv", file_meta(100))])
        .expect("batch 1");
    db.finish_scan(s1.id, false, &[]).expect("finish 1");
    let missing: Option<i64> = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("row 2");
    assert!(missing.is_none());
    let s2 = db.begin_scan(second_source.id).expect("begin 2");
    db.write_scan_batch(
        s2.id,
        &[
            scanned("later.mkv", file_meta(100)),
            scanned("other.mkv", file_meta(100)),
        ],
    )
    .expect("batch 2");
    db.finish_scan(s2.id, false, &[]).expect("finish 2");
    let s3 = db.begin_scan(second_source.id).expect("begin 3");
    db.write_scan_batch(s3.id, &[scanned("other.mkv", file_meta(100))])
        .expect("batch 3");
    db.finish_scan(s3.id, false, &[]).expect("finish 3");
    let missing: Option<i64> = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("row 3");
    assert!(missing.is_some());
    let _ = other;
    let _ = db;
}

#[test]
fn begin_scan_interrupts_previous_and_closed_scans_reject_writes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a6-source");
    let scan1 = db.begin_scan(source.id).expect("scan1");
    db.write_scan_batch(scan1.id, &[scanned("one.mkv", file_meta(100))])
        .expect("scan1 batch");
    let scan2 = db.begin_scan(source.id).expect("scan2");
    let scan1_status: String = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT status FROM scans WHERE id = ?1",
            params![scan1.id as i64],
            |row| row.get(0),
        )
        .expect("status");
    assert_eq!(scan1_status, "interrupted");
    assert!(matches!(
        db.write_scan_batch(scan1.id, &[]),
        Err(StorageError::InvalidState(_))
    ));
    assert!(matches!(
        db.finish_scan(scan1.id, false, &[]),
        Err(StorageError::InvalidState(_))
    ));
    assert!(matches!(
        db.abort_scan(scan1.id),
        Err(StorageError::InvalidState(_))
    ));
    db.write_scan_batch(scan2.id, &[scanned("two.mkv", file_meta(100))])
        .expect("scan2 batch");
    db.finish_scan(scan2.id, false, &[]).expect("scan2 finish");
}

#[test]
fn empty_completed_scan_requires_allow_empty() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a7-source");
    let (_, movie) = add_movie(db, source.id, "kept.mkv", "Kept Movie", Some(9701));
    let empty = db.begin_scan(source.id).expect("empty scan");
    let finish = db
        .finish_scan(empty.id, false, &[])
        .expect("finish protected");
    assert!(finish.empty_scan_skipped);
    assert_eq!(finish.files_marked_missing, 0);
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 1);
    assert!(db.get_movie(movie.id).expect("movie").is_some());

    let allowed = db.begin_scan(source.id).expect("allowed scan");
    let finish = db
        .finish_scan(allowed.id, true, &[])
        .expect("finish allowed");
    assert!(!finish.empty_scan_skipped);
    assert_eq!(finish.files_marked_missing, 1);
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 0);
    assert!(db.get_movie(movie.id).expect("movie").is_some());
}

#[test]
fn scan_compares_only_basic_fields_and_keeps_probe_state_separate() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "b1-source");
    let session = db.begin_scan(source.id).expect("begin");
    let batch = db
        .write_scan_batch(
            session.id,
            &[ScannedFile {
                locator: "b1.mkv".to_string(),
                size_bytes: 100,
                modified_at_epoch_sec: Some(10),
                etag: Some("e1".to_string()),
            }],
        )
        .expect("new file");
    let file_id = batch.new_file_ids[0];
    assert_eq!(db.list_unprobed_files(10).expect("unprobed").len(), 1);
    let probe = probe_meta(3840, 2160, HdrFormat::Hdr10);
    db.write_file_probe(file_id, &probe).expect("write probe");
    assert!(db.list_unprobed_files(10).expect("probed").is_empty());
    let movie = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("Probed Movie", Some(11001)))
        .expect("movie");
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    let meta = &detail.versions[0].file.metadata;
    assert_eq!(meta.duration_ms, Some(600_000));
    assert_eq!(meta.width, Some(3840));
    assert_eq!(meta.height, Some(2160));
    assert_eq!(meta.hdr_format, Some(HdrFormat::Hdr10));

    let unchanged = db
        .write_scan_batch(
            session.id,
            &[ScannedFile {
                locator: "b1.mkv".to_string(),
                size_bytes: 100,
                modified_at_epoch_sec: Some(10),
                etag: Some("e1".to_string()),
            }],
        )
        .expect("unchanged batch");
    assert_eq!(unchanged.unchanged_file_ids, vec![file_id]);
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions[0].file.metadata.height, Some(2160));
    assert!(db.list_unprobed_files(10).expect("still empty").is_empty());

    let changed = db
        .write_scan_batch(
            session.id,
            &[ScannedFile {
                locator: "b1.mkv".to_string(),
                size_bytes: 200,
                modified_at_epoch_sec: Some(20),
                etag: Some("e2".to_string()),
            }],
        )
        .expect("changed batch");
    assert_eq!(changed.changed_file_ids, vec![file_id]);
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    let meta = &detail.versions[0].file.metadata;
    assert_eq!(meta.duration_ms, None);
    assert_eq!(meta.width, None);
    assert_eq!(meta.height, None);
    assert_eq!(meta.hdr_format, None);
    assert_eq!(db.list_unprobed_files(10).expect("unprobed again").len(), 1);
    db.finish_scan(session.id, false, &[]).expect("finish");
}

#[test]
fn unknown_probe_values_are_not_filtered_or_counted_as_sd_or_sdr() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "b1-unknown");
    let batch = scan_files(db, source.id, &[scanned("unknown.mkv", file_meta(100))]);
    let _movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Unknown Media", Some(11101)),
        )
        .expect("movie");
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                hdr_format: Some(HdrFormat::Sdr),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("sdr filter");
    assert_eq!(page.total, 0);
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                resolution: Some(ResolutionBucket::Sd),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("sd filter");
    assert_eq!(page.total, 0);
    let facets = db.get_library_facets().expect("facets");
    assert!(facets.hdr_formats.iter().all(|facet| facet.value != "sdr"));
    assert!(facets.resolutions.iter().all(|facet| facet.value != "sd"));

    db.write_file_probe(batch.new_file_ids[0], &probe_meta(640, 480, HdrFormat::Sdr))
        .expect("probe sd");
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                hdr_format: Some(HdrFormat::Sdr),
                resolution: Some(ResolutionBucket::Sd),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("sd sdr filter");
    assert_eq!(page.total, 1);
    let facets = db.get_library_facets().expect("facets after probe");
    assert!(facets
        .hdr_formats
        .iter()
        .any(|facet| facet.value == "sdr" && facet.count == 1));
    assert!(facets
        .resolutions
        .iter()
        .any(|facet| facet.value == "sd" && facet.count == 1));
}

#[test]
fn scan_history_is_bounded_and_seen_rows_are_removed() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "b2-source");
    for index in 0..25 {
        let session = db.begin_scan(source.id).expect("begin");
        db.write_scan_batch(
            session.id,
            &[scanned(&format!("f{index}.mkv"), file_meta(100))],
        )
        .expect("batch");
        db.finish_scan(session.id, false, &[]).expect("finish");
    }
    let conn = db.read_conn().expect("read");
    let scans: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM scans WHERE source_id = ?1",
            params![source.id as i64],
            |row| row.get(0),
        )
        .expect("scan count");
    assert_eq!(scans, 20);
    let remaining_seen: i64 = conn
        .query_row("SELECT COUNT(*) FROM scan_seen_files", [], |row| row.get(0))
        .expect("seen count");
    assert_eq!(remaining_seen, 0);
    drop(conn);

    let session = db.begin_scan(source.id).expect("abort begin");
    db.write_scan_batch(session.id, &[scanned("abort.mkv", file_meta(100))])
        .expect("abort batch");
    let before: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM scan_seen_files", [], |row| row.get(0))
        .expect("seen before");
    assert_eq!(before, 1);
    db.abort_scan(session.id).expect("abort");
    let after: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM scan_seen_files", [], |row| row.get(0))
        .expect("seen after");
    assert_eq!(after, 0);

    let session = db.begin_scan(source.id).expect("fail begin");
    db.write_scan_batch(session.id, &[scanned("fail.mkv", file_meta(100))])
        .expect("fail batch");
    db.fail_scan(session.id, "fictional failure").expect("fail");
    let after_fail: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM scan_seen_files", [], |row| row.get(0))
        .expect("seen after fail");
    assert_eq!(after_fail, 0);
}

#[test]
fn cancel_scan_keeps_source_available_while_disconnect_marks_unavailable() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "b3-source");
    let scan = db.begin_scan(source.id).expect("begin");
    db.write_scan_batch(scan.id, &[scanned("cancel.mkv", file_meta(100))])
        .expect("batch");
    let finish = db.cancel_scan(scan.id).expect("cancel");
    assert_eq!(finish.status, ScanStatus::Interrupted);
    assert!(
        db.get_source(source.id)
            .expect("source")
            .expect("exists")
            .available
    );

    let scan = db.begin_scan(source.id).expect("begin abort");
    db.write_scan_batch(scan.id, &[scanned("abort.mkv", file_meta(100))])
        .expect("batch abort");
    db.abort_scan(scan.id).expect("abort");
    assert!(
        !db.get_source(source.id)
            .expect("source")
            .expect("exists")
            .available
    );

    db.set_source_available(source.id, true)
        .expect("set available");
    let scan = db.begin_scan(source.id).expect("begin fail");
    db.fail_scan(scan.id, "network error").expect("fail");
    assert!(
        !db.get_source(source.id)
            .expect("source")
            .expect("exists")
            .available
    );
}

#[test]
fn progress_separates_updated_time_from_last_played_time() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c1-source");
    let (file_id, movie) = add_movie(db, source.id, "c1.mkv", "Timeline Movie", Some(12001));
    db.set_movie_progress(movie.id, 100_000, 600_000, 100)
        .expect("play progress");
    let (updated, last_played): (i64, Option<i64>) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT updated_at_epoch_sec, last_played_at_epoch_sec
             FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row");
    assert_eq!(updated, 100);
    assert_eq!(last_played, Some(100));

    db.mark_movie_watched(movie.id, true).expect("mark watched");
    let (updated, last_played, position, watched): (i64, Option<i64>, i64, i64) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT updated_at_epoch_sec, last_played_at_epoch_sec, position_ms, watched
             FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("row");
    assert_eq!(last_played, Some(100));
    assert_eq!(position, 0);
    assert_eq!(watched, 1);
    assert!(updated > 100);

    db.set_movie_progress(movie.id, 120_000, 600_000, 200)
        .expect("replay");
    let (updated, last_played): (i64, Option<i64>) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT updated_at_epoch_sec, last_played_at_epoch_sec
             FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row");
    assert_eq!(updated, 200);
    assert_eq!(last_played, Some(200));
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );

    db.mark_movie_watched(movie.id, false).expect("unwatch");
    assert!(db.get_movie_progress(movie.id).expect("progress").is_none());
    let state_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("state count");
    assert_eq!(state_count, 0);

    db.mark_movie_watched(movie.id, true)
        .expect("mark watched again");
    let (last_played, position): (Option<i64>, i64) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT last_played_at_epoch_sec, position_ms
             FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row");
    assert!(last_played.is_none());
    assert_eq!(position, 0);
}

#[test]
fn movie_and_file_continue_watching_include_rewatches() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c2-source");
    let (_, movie) = add_movie(db, source.id, "c2.mkv", "Rewatch Movie", Some(12101));
    db.set_movie_progress(movie.id, 560_000, 600_000, 100)
        .expect("finish movie");
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );
    db.set_movie_progress(movie.id, 120_000, 600_000, 200)
        .expect("rewatch movie");
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );
    let file_id = db.register_file(source.id, "c2-file.mkv").expect("file");
    db.set_file_progress(file_id, 560_000, 600_000, 100)
        .expect("finish file");
    db.set_file_progress(file_id, 120_000, 600_000, 200)
        .expect("rewatch file");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .any(|item| item.movie.as_ref().map(|m| m.id) == Some(movie.id)));
    assert!(items
        .iter()
        .any(|item| item.file.as_ref().map(|f| f.id) == Some(file_id)));
}

#[test]
fn show_continue_uses_latest_eligible_action_and_rewatch_fallback() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c3-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("c3e1.mkv", file_meta(100)),
            scanned("c3e2.mkv", file_meta(100)),
            scanned("c3e3.mkv", file_meta(100)),
            scanned("c3b1.mkv", file_meta(100)),
            scanned("c3b2.mkv", file_meta(100)),
            scanned("c3b3.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("C3 Show", Some(12200)))
        .expect("show");
    let e1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[0]]);
    let e2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[1]]);
    let e3 = add_episode(db, show.id, 1, 3, "Three", &[batch.new_file_ids[2]]);
    db.set_episode_progress(e1.id, 2_280_000, 2_400_000, 100)
        .expect("e1 watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e2.id);

    db.set_episode_progress(e2.id, 10_000, 2_400_000, 300)
        .expect("e2 just opened");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item stays");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e2.id);

    db.set_episode_progress(e3.id, 120_000, 2_400_000, 200)
        .expect("e3 in progress");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item e3");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e3.id);

    db.set_episode_progress(e1.id, 120_000, 2_400_000, 400)
        .expect("e1 rewatch progress");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item e1 rewatch");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e1.id);

    let show_b = db
        .test_write_show_scrape(&show_scrape("C3 Rewatch", Some(12201)))
        .expect("show b");
    let b1 = add_episode(db, show_b.id, 1, 1, "B One", &[batch.new_file_ids[3]]);
    let b2 = add_episode(db, show_b.id, 1, 2, "B Two", &[batch.new_file_ids[4]]);
    let b3 = add_episode(db, show_b.id, 1, 3, "B Three", &[batch.new_file_ids[5]]);
    db.set_episode_progress(b1.id, 2_280_000, 2_400_000, 10)
        .expect("b1 watched");
    db.set_episode_progress(b2.id, 2_280_000, 2_400_000, 20)
        .expect("b2 watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show_b.id))
        .expect("b3 next");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, b3.id);
    assert_eq!(show_item.position_ms, 0);

    db.set_episode_progress(b3.id, 2_280_000, 2_400_000, 30)
        .expect("b3 watched");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.show.as_ref().map(|s| s.id) != Some(show_b.id)));

    db.mark_episode_watched(b3.id, true)
        .expect("mark last regular");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.show.as_ref().map(|s| s.id) != Some(show_b.id)));
}

#[test]
fn next_episode_skips_missing_files_but_keeps_unavailable_sources() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "c4-a");
    let source_b = create_source(db, "c4-b");
    let batch_a = scan_files(db, source_a.id, &[scanned("c4e1.mkv", file_meta(100))]);
    let batch_b = scan_files(db, source_b.id, &[scanned("c4e3.mkv", file_meta(100))]);
    let show = db
        .test_write_show_scrape(&show_scrape("C4 Show", Some(12300)))
        .expect("show");
    let e1 = add_episode(db, show.id, 1, 1, "One", &[batch_a.new_file_ids[0]]);
    let _e2 = add_episode(db, show.id, 1, 2, "Two No File", &[]);
    let e3 = add_episode(db, show.id, 1, 3, "Three", &[batch_b.new_file_ids[0]]);
    let abort_scan = db.begin_scan(source_b.id).expect("abort begin");
    db.abort_scan(abort_scan.id).expect("abort source b");

    let adjacent = db
        .get_adjacent_episodes(e1.id, None)
        .expect("adjacent")
        .expect("exists");
    assert!(adjacent.previous.is_none());
    assert_eq!(adjacent.next.expect("next").id, e3.id);
    assert_eq!(adjacent.next_available, Some(false));
    let back = db
        .get_adjacent_episodes(e3.id, None)
        .expect("adjacent back")
        .expect("exists");
    assert_eq!(back.previous.expect("prev").id, e1.id);
    assert_eq!(back.previous_available, Some(true));

    db.set_episode_progress(e1.id, 2_280_000, 2_400_000, 100)
        .expect("e1 watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show continue");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e3.id);
    assert!(!show_item.available);
}

#[test]
fn specials_and_regular_episodes_walk_separately() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c5-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("s0e1.mkv", file_meta(100)),
            scanned("s0e2.mkv", file_meta(100)),
            scanned("s1e1.mkv", file_meta(100)),
            scanned("s1e2.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("C5 Show", Some(12400)))
        .expect("show");
    let s0e1 = add_episode(db, show.id, 0, 1, "Special One", &[batch.new_file_ids[0]]);
    let s0e2 = add_episode(db, show.id, 0, 2, "Special Two", &[batch.new_file_ids[1]]);
    let s1e1 = add_episode(db, show.id, 1, 1, "Regular One", &[batch.new_file_ids[2]]);
    let s1e2 = add_episode(db, show.id, 1, 2, "Regular Two", &[batch.new_file_ids[3]]);

    let special_adj = db
        .get_adjacent_episodes(s0e1.id, None)
        .expect("special adj")
        .expect("exists");
    assert!(special_adj.previous.is_none());
    assert_eq!(special_adj.next.expect("next").id, s0e2.id);
    let regular_adj = db
        .get_adjacent_episodes(s1e1.id, None)
        .expect("regular adj")
        .expect("exists");
    assert!(regular_adj.previous.is_none());
    assert_eq!(regular_adj.next.expect("next").id, s1e2.id);

    db.set_episode_progress(s0e1.id, 2_280_000, 2_400_000, 100)
        .expect("special watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("special continue");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, s0e2.id);

    db.set_episode_progress(s1e1.id, 2_280_000, 2_400_000, 200)
        .expect("regular watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("regular continue");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, s1e2.id);

    db.set_episode_progress(s1e2.id, 2_280_000, 2_400_000, 300)
        .expect("regular last watched");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.show.as_ref().map(|s| s.id) != Some(show.id)));

    // Specials do not affect whole-show watched while regular episodes exist.
    db.mark_episode_watched(s1e1.id, false)
        .expect("unwatch regular");
    db.mark_episode_watched(s1e2.id, false)
        .expect("unwatch regular 2");
    db.mark_episode_watched(s0e1.id, true)
        .expect("watch special");
    db.mark_episode_watched(s0e2.id, true)
        .expect("watch special 2");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);
    db.mark_episode_watched(s1e1.id, true)
        .expect("watch regular");
    db.mark_episode_watched(s1e2.id, true)
        .expect("watch regular 2");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    let special_only = db
        .test_write_show_scrape(&show_scrape("Special Only", Some(12401)))
        .expect("special only show");
    let only_batch = scan_files(
        db,
        source.id,
        &[scanned("only-special.mkv", file_meta(100))],
    );
    let only_ep = add_episode(
        db,
        special_only.id,
        0,
        1,
        "Only Special",
        &[only_batch.new_file_ids[0]],
    );
    db.mark_episode_watched(only_ep.id, true)
        .expect("watch only special");
    let watched = show_watched(db, special_only.id);
    assert_eq!(watched, 1);
}

#[test]
fn show_watched_counts_only_episodes_with_files_and_refreshes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "c6-a");
    let source_b = create_source(db, "c6-b");
    let batch = scan_files(db, source_a.id, &[scanned("c6e1.mkv", file_meta(100))]);
    let show = db
        .test_write_show_scrape(&show_scrape("C6 Show", Some(12500)))
        .expect("show");
    let e1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[0]]);
    let e2 = add_episode(db, show.id, 1, 2, "Two", &[]);
    db.set_episode_progress(e1.id, 2_280_000, 2_400_000, 100)
        .expect("e1 watched");
    assert!(db.get_show(show.id).expect("show").expect("row").id == show.id);
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    // Adding a file to episode two makes the show unwatched until it is watched.
    let batch_b = scan_files(db, source_b.id, &[scanned("c6e2.mkv", file_meta(100))]);
    let _ = test_write_episode_scrape(
        db,
        show.id,
        1,
        &episode_scrape(2, "Two", Some(12502)),
        &[batch_b.new_file_ids[0]],
    )
    .expect("link e2");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);

    db.mark_episode_watched(e2.id, true).expect("e2 watched");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    db.mark_episode_watched(e2.id, false).expect("e2 unwatched");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);

    // Removing the source with episode two removes it from the count.
    db.remove_source(source_b.id).expect("remove");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    db.create_source(&source_input("c6-b", SourceKind::Local))
        .expect("restore");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);

    // Missing the episode-two file also removes it from the count.
    let scan = db.begin_scan(source_b.id).expect("scan b");
    db.finish_scan(scan.id, true, &[]).expect("empty scan");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    // Restoring the file brings the unwatched episode back.
    let scan = db.begin_scan(source_b.id).expect("scan restore");
    db.write_scan_batch(scan.id, &[scanned("c6e2.mkv", file_meta(100))])
        .expect("restore batch");
    db.finish_scan(scan.id, false, &[]).expect("restore finish");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);

    // Deleting the source with episode two removes it from the count too.
    db.delete_source(source_b.id).expect("delete source b");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);
}

#[test]
fn recently_added_uses_latest_episode_file_time_and_stays_stable() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c7-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("c7e1.mkv", file_meta(100)),
            scanned("c7e2.mkv", file_meta(100)),
            scanned("c7movie.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("C7 Show", Some(12600)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "C7 One", &[batch.new_file_ids[0]]);
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[2]],
            &movie_scrape("C7 Movie", Some(12610)),
        )
        .expect("movie");
    // Pin the show's first episode much earlier than the movie.
    {
        let conn = db.write_conn().expect("write");
        conn.execute(
            "UPDATE episodes SET first_file_added_at_epoch_sec = 100 WHERE id = ?1",
            params![ep1.id as i64],
        )
        .expect("pin ep1");
        conn.execute(
            "UPDATE shows SET added_at_epoch_sec = 100,
                latest_episode_added_at_epoch_sec = 100 WHERE id = ?1",
            params![show.id as i64],
        )
        .expect("pin show");
        conn.execute(
            "UPDATE movies SET added_at_epoch_sec = 200 WHERE id = ?1",
            params![movie.id as i64],
        )
        .expect("pin movie");
    }
    let recent = db.get_recently_added(10).expect("recent old order");
    assert_eq!(recent[0].id, movie.id);

    // A new episode with its first file moves the show ahead of the movie.
    let _ep2 = add_episode(db, show.id, 1, 2, "C7 Two", &[batch.new_file_ids[1]]);
    let recent = db.get_recently_added(10).expect("recent new ep");
    assert_eq!(recent[0].media_type, MediaType::Show);
    assert_eq!(recent[0].id, show.id);

    // Removing and re-adding the source or rescraping keeps the old timestamp.
    {
        let conn = db.write_conn().expect("write");
        conn.execute(
            "UPDATE episodes SET first_file_added_at_epoch_sec = 100
             WHERE show_id = ?1",
            params![show.id as i64],
        )
        .expect("pin all episodes");
        conn.execute(
            "UPDATE shows SET latest_episode_added_at_epoch_sec = 100 WHERE id = ?1",
            params![show.id as i64],
        )
        .expect("pin show old");
    }
    db.delete_source(source.id).expect("delete source");
    let source2 = create_source(db, "c7-source-2");
    let batch2 = scan_files(db, source2.id, &[scanned("c7e2.mkv", file_meta(100))]);
    let _ = test_write_episode_scrape(
        db,
        show.id,
        1,
        &episode_scrape(2, "C7 Two", Some(12602)),
        &[batch2.new_file_ids[0]],
    )
    .expect("rescape ep2");
    let recent = db.get_recently_added(10).expect("recent after readd");
    assert_eq!(recent[0].id, movie.id);
}
