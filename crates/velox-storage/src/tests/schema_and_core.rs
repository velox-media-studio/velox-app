use super::*;

#[test]
fn newer_schema_version_is_rejected_without_touching_file() {
    let _serial = serial_test_guard();
    // A library of this build that a later one upgraded, and an unknown file.
    for (newer, library) in [(3, true), (99, false)] {
        let path = unique_db_path();
        remove_db_files(&path);
        if library {
            drop(VeloxDatabase::open(&path).expect("current library"));
        }
        {
            let conn = Connection::open(&path).expect("raw open");
            conn.execute_batch(&format!(
                "CREATE TABLE marker (x INTEGER); PRAGMA user_version = {newer};
                 PRAGMA wal_checkpoint(TRUNCATE);"
            ))
            .expect("newer schema");
        }
        let before = fs::read(&path).expect("read before");
        let result = VeloxDatabase::open(&path);
        match result {
            Err(StorageError::UnsupportedSchemaVersion { found, supported }) => {
                assert_eq!(found, newer);
                assert_eq!(supported, crate::schema::CURRENT_SCHEMA_VERSION);
            }
            Err(other) => panic!("unexpected error: {other}"),
            Ok(_) => panic!("newer schema must be rejected"),
        }
        let after = fs::read(&path).expect("read after");
        assert_eq!(before, after, "version {newer}");
        remove_db_files(&path);
    }
}

#[test]
fn foreign_keys_are_enabled_on_every_connection() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    {
        let write = db.write_conn().expect("write conn");
        let enabled: i64 = write
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("write pragma");
        assert_eq!(enabled, 1);
    }
    {
        let read = db.read_conn().expect("read conn");
        let enabled: i64 = read
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("read pragma");
        assert_eq!(enabled, 1);
        let journal: String = read
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal mode");
        assert_eq!(journal.to_lowercase(), "wal");
    }
    let source = create_source(db, "cascade-source");
    let batch = scan_files(db, source.id, &[scanned("a.mkv", file_meta(50))]);
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Cascade", Some(501)),
        )
        .expect("scrape");
    assert_eq!(
        db.get_movie_detail(movie.id)
            .expect("detail")
            .expect("movie detail")
            .versions
            .len(),
        1
    );
    // Removing a source keeps files, links and progress.
    assert!(db
        .remove_source(source.id)
        .expect("remove source")
        .is_some());
    assert!(db.get_source(source.id).expect("removed source").is_none());
    let files: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .expect("count files");
    assert_eq!(files, 1);
    let links: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM movie_files", [], |row| row.get(0))
        .expect("count links");
    assert_eq!(links, 1);
    // A hard row delete still cascades through foreign keys.
    db.write_conn()
        .expect("write")
        .execute(
            "DELETE FROM sources WHERE id = ?1",
            params![source.id as i64],
        )
        .expect("hard delete source");
    let files: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .expect("count files after cascade");
    assert_eq!(files, 0);
    let links: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM movie_files", [], |row| row.get(0))
        .expect("count links after cascade");
    assert_eq!(links, 0);
    assert!(db.get_movie(movie.id).expect("movie").is_some());
    let bad_scan = db.begin_scan(999_999);
    assert!(matches!(
        bad_scan,
        Err(StorageError::NotFound {
            entity: "source",
            id: 999_999
        })
    ));
}

#[test]
fn scan_marks_missing_only_after_complete_finish() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "scan-source");
    let first = scan_files(
        db,
        source.id,
        &[
            scanned("a.mkv", file_meta(100)),
            scanned("b.mkv", file_meta(200)),
        ],
    );
    assert_eq!(first.new_file_ids.len(), 2);
    let movie = db
        .test_write_movie_scrape(
            &[first.new_file_ids[1]],
            &movie_scrape("Still Here", Some(601)),
        )
        .expect("scrape");

    let session = db.begin_scan(source.id).expect("begin");
    db.write_scan_batch(session.id, &[scanned("a.mkv", file_meta(100))])
        .expect("batch");
    let aborted = db.abort_scan(session.id).expect("abort");
    assert_eq!(aborted.status, ScanStatus::Interrupted);
    assert_eq!(aborted.files_marked_missing, 0);
    let missing_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM files WHERE missing_since_epoch_sec IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("count missing");
    assert_eq!(missing_count, 0);
    let page = db
        .get_library_page(&LibraryQuery::default())
        .expect("library");
    assert_eq!(page.total, 1);

    // Start another scan and never finish it; nothing may be marked missing.
    let abandoned = db.begin_scan(source.id).expect("begin abandoned");
    db.write_scan_batch(abandoned.id, &[scanned("a.mkv", file_meta(100))])
        .expect("batch abandoned");
    let missing_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM files WHERE missing_since_epoch_sec IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("count missing");
    assert_eq!(missing_count, 0);

    // A completed scan marks unseen files missing.
    let session = db.begin_scan(source.id).expect("begin complete");
    db.write_scan_batch(session.id, &[scanned("a.mkv", file_meta(100))])
        .expect("batch complete");
    let finished = db.finish_scan(session.id, false, &[]).expect("finish");
    assert_eq!(finished.status, ScanStatus::Completed);
    assert_eq!(finished.files_marked_missing, 1);
    let missing_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM files WHERE missing_since_epoch_sec IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("count missing");
    assert_eq!(missing_count, 1);
    let page = db
        .get_library_page(&LibraryQuery::default())
        .expect("library");
    assert_eq!(page.total, 0);
    let progress = db.get_movie_detail(movie.id).expect("detail");
    assert!(progress.is_some());
}

#[test]
fn scan_batches_report_new_changed_and_unchanged() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "batch-source");
    let session = db.begin_scan(source.id).expect("begin");
    let first = db
        .write_scan_batch(
            session.id,
            &[
                scanned("a.mkv", file_meta(100)),
                scanned("b.mkv", file_meta(200)),
            ],
        )
        .expect("first batch");
    assert_eq!(first.new_file_ids.len(), 2);
    assert!(first.changed_file_ids.is_empty());
    assert!(first.unchanged_file_ids.is_empty());

    let second = db
        .write_scan_batch(
            session.id,
            &[
                scanned("a.mkv", file_meta(100)),
                scanned("b.mkv", file_meta(250)),
                scanned("c.mkv", file_meta(300)),
            ],
        )
        .expect("second batch");
    assert_eq!(second.new_file_ids.len(), 1);
    assert_eq!(second.changed_file_ids.len(), 1);
    assert_eq!(second.unchanged_file_ids.len(), 1);
    assert_eq!(second.unchanged_file_ids[0], first.new_file_ids[0]);
    assert_eq!(second.changed_file_ids[0], first.new_file_ids[1]);
    db.finish_scan(session.id, false, &[]).expect("finish");
}

#[test]
fn missing_movie_hidden_progress_kept_and_unavailable_source_visible() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "nas-source");
    let (_, movie) = add_movie(
        db,
        source.id,
        "movie.mkv",
        "Hidden But Remembered",
        Some(701),
    );
    db.set_movie_progress(movie.id, 120_000, 600_000, 1000)
        .expect("progress");

    let session = db.begin_scan(source.id).expect("begin empty");
    let finish = db.finish_scan(session.id, true, &[]).expect("finish empty");
    assert_eq!(finish.files_marked_missing, 1);
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .total,
        0
    );
    let progress = db
        .get_movie_progress(movie.id)
        .expect("progress read")
        .expect("progress kept");
    assert_eq!(progress.position_ms, 120_000);
    assert!(db.get_movie(movie.id).expect("movie").is_some());

    // A second source with the same movie makes it visible again with progress.
    let source_b = create_source(db, "backup-source");
    let (_, recovered) = add_movie(
        db,
        source_b.id,
        "backup.mkv",
        "Hidden But Remembered",
        Some(701),
    );
    assert_eq!(recovered.id, movie.id);
    assert_eq!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("kept")
            .position_ms,
        120_000
    );
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 1);

    // Unavailable source keeps its movies visible and marks versions unavailable.
    let source_c = create_source(db, "offline-source");
    let (_, movie_c) = add_movie(db, source_c.id, "offline.mkv", "Offline Movie", Some(702));
    let session = db.begin_scan(source_c.id).expect("begin offline");
    db.abort_scan(session.id).expect("abort offline");
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 2);
    let item = page
        .items
        .iter()
        .find(|item| item.id == movie_c.id)
        .expect("offline movie visible");
    assert!(!item.available);
    let detail = db
        .get_movie_detail(movie_c.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 1);
    assert!(!detail.versions[0].source_available);
    assert!(!detail.versions[0].available);
}

#[test]
fn readding_source_recovers_by_tmdb_then_title_and_year() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "original-source");
    let (_, movie) = add_movie(db, source.id, "orbit.mkv", "Fictional Orbit", Some(801));
    db.set_movie_progress(movie.id, 180_000, 600_000, 2000)
        .expect("progress");
    assert!(db.delete_source(source.id).expect("delete source"));
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .total,
        0
    );
    assert!(db.get_movie(movie.id).expect("movie").is_some());

    let source_again = create_source(db, "readded-source");
    let (_, recovered) = add_movie(
        db,
        source_again.id,
        "orbit-copy.mkv",
        "Fictional Orbit Different Title",
        Some(801),
    );
    assert_eq!(recovered.id, movie.id);
    let progress = db
        .get_movie_progress(movie.id)
        .expect("progress")
        .expect("kept");
    assert_eq!(progress.position_ms, 180_000);

    // Title + year fallback when no TMDB id exists.
    let source_b = create_source(db, "title-source");
    let batch = scan_files(db, source_b.id, &[scanned("harbor.mkv", file_meta(100))]);
    let mut scrape = movie_scrape("Harbor Lights", None);
    scrape.year = Some(2019);
    let by_title = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("title scrape");
    db.set_movie_progress(by_title.id, 90_000, 600_000, 2100)
        .expect("title progress");
    assert!(db.delete_source(source_b.id).expect("delete title source"));

    let source_c = create_source(db, "title-source-again");
    let batch = scan_files(db, source_c.id, &[scanned("harbor2.mkv", file_meta(100))]);
    let mut scrape_same = movie_scrape("harbor lights", None);
    scrape_same.year = Some(2019);
    let recovered_title = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape_same)
        .expect("title reread");
    assert_eq!(recovered_title.id, by_title.id);
    assert_eq!(
        db.get_movie_progress(by_title.id)
            .expect("progress")
            .expect("kept")
            .position_ms,
        90_000
    );

    let mut scrape_other_year = movie_scrape("Harbor Lights", None);
    scrape_other_year.year = Some(2024);
    let different = db
        .test_write_movie_scrape(&[], &scrape_other_year)
        .expect("different year");
    assert_ne!(different.id, by_title.id);
}

#[test]
fn manual_match_merge_and_split_survive_scraping() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "manual-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("one.mkv", file_meta(100)),
            scanned("two.mkv", file_meta(200)),
            scanned("three.mkv", file_meta(300)),
        ],
    );
    let file_one = batch.new_file_ids[0];
    let file_two = batch.new_file_ids[1];
    let file_three = batch.new_file_ids[2];
    let movie_one = db
        .test_write_movie_scrape(&[file_one], &movie_scrape("Manual One", Some(901)))
        .expect("movie one");
    let movie_two = db
        .test_write_movie_scrape(&[file_two], &movie_scrape("Manual Two", Some(902)))
        .expect("movie two");
    let movie_three = db
        .test_write_movie_scrape(&[file_three], &movie_scrape("Manual Three", Some(903)))
        .expect("movie three");

    db.link_files(
        &[file_two],
        &FileTarget::Movie(movie_one.id),
        MatchOrigin::Manual,
    )
    .expect("merge");
    assert!(db.get_movie(movie_two.id).expect("old gone").is_none());
    let detail = db
        .get_movie_detail(movie_one.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 2);
    assert!(detail
        .versions
        .iter()
        .any(|version| version.file.id == file_two && version.manual_link));

    let auto_again = db
        .write_movie_match(
            &[file_two],
            &movie_scrape("Manual Two Scraped", Some(902)),
            MatchOrigin::Auto,
        )
        .expect("locked scrape");
    assert!(auto_again.item.is_none());
    assert_eq!(auto_again.skipped, vec![file_two]);
    let movie_one_after = db
        .get_movie(movie_one.id)
        .expect("movie one")
        .expect("exists");
    assert_eq!(movie_one_after.title, "Manual One");

    db.link_files(
        &[file_three],
        &FileTarget::Movie(movie_one.id),
        MatchOrigin::Manual,
    )
    .expect("manual match");
    assert!(db.get_movie(movie_three.id).expect("three gone").is_none());
    let locked = db
        .write_movie_match(
            &[file_three],
            &movie_scrape("Completely Different", Some(999)),
            MatchOrigin::Auto,
        )
        .expect("locked match scrape");
    assert!(locked.item.is_none());
    assert_eq!(locked.skipped, vec![file_three]);

    let auto_other = db
        .write_movie_match(
            &[file_one],
            &movie_scrape("Updated Same Id", Some(901)),
            MatchOrigin::Auto,
        )
        .expect("same id update");
    let updated = auto_other.item.expect("updated movie");
    assert_eq!(updated.id, movie_one.id);
    assert_eq!(updated.title, "Updated Same Id");

    let split = db
        .split_movie(movie_one.id, &[file_two], "Split Film", Some(2000))
        .expect("split");
    assert_ne!(split.id, movie_one.id);
    assert_eq!(split.match_status, MatchStatus::Unmatched);
    assert_eq!(split.tmdb_id, None);
    let split_scrape = db
        .write_movie_match(
            &[file_two],
            &movie_scrape("Merge Back Attempt", Some(902)),
            MatchOrigin::Auto,
        )
        .expect("split locked");
    assert!(split_scrape.item.is_none());
    let detail_one = db
        .get_movie_detail(movie_one.id)
        .expect("detail")
        .expect("movie");
    assert!(!detail_one
        .versions
        .iter()
        .any(|version| version.file.id == file_two));
}

#[test]
fn watched_flag_survives_rewatch_until_explicitly_cleared() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "watch-source");
    let (file_id, movie) = add_movie(db, source.id, "watch.mkv", "Watch State", Some(1001));
    db.save_play_state(file_id, 560_000, 600_000, false, 10)
        .expect("finish via ratio");
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );

    // Replaying from the beginning saves low progress but must stay watched.
    db.save_play_state(file_id, 1_000, 600_000, false, 20)
        .expect("rewatch progress");
    let progress = db
        .get_movie_progress(movie.id)
        .expect("progress")
        .expect("row");
    assert!(progress.watched);
    assert_eq!(progress.position_ms, 1_000);

    db.set_movie_progress(movie.id, 2_000, 600_000, 30)
        .expect("helper progress");
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );

    db.mark_movie_watched(movie.id, false).expect("unwatch");
    assert!(db.get_movie_progress(movie.id).expect("progress").is_none());

    db.mark_movie_watched(movie.id, true).expect("watch");
    let watched = db
        .get_movie_progress(movie.id)
        .expect("progress")
        .expect("row");
    assert!(watched.watched);
    assert_eq!(watched.position_ms, 0);
}

#[test]
fn settings_round_trip() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    assert_eq!(db.get_setting("theme").expect("get"), None);
    db.set_setting("theme", "dark").expect("set");
    assert_eq!(
        db.get_setting("theme").expect("get"),
        Some("dark".to_string())
    );
    db.set_setting("theme", "light").expect("update");
    assert_eq!(
        db.get_setting("theme").expect("get"),
        Some("light".to_string())
    );
    assert!(db.delete_setting("theme").expect("delete"));
    assert_eq!(db.get_setting("theme").expect("get"), None);
}

#[test]
fn image_cache_evicts_lru_but_keeps_pause_frames() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "image-cache");
    let batch = scan_files(db, source.id, &[scanned("pause.mkv", file_meta(100))]);
    let pause_file = batch.new_file_ids[0];
    let owner = MediaRef::Movie(1);
    let poster = db
        .save_image(
            owner,
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/poster.jpg".to_string()),
                local_path: Some("poster.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 100,
                last_used_at_epoch_sec: Some(10),
            },
        )
        .expect("poster");
    let backdrop = db
        .save_image(
            owner,
            &ImageInput {
                kind: ImageKind::Backdrop,
                remote_url: Some("https://example.invalid/backdrop.jpg".to_string()),
                local_path: Some("backdrop.jpg".to_string()),
                width: Some(1280),
                height: Some(720),
                size_bytes: 200,
                last_used_at_epoch_sec: Some(20),
            },
        )
        .expect("backdrop");
    let replaced = db
        .save_pause_frame(pause_file, "pause.jpg", Some(1920), Some(1080), 500)
        .expect("pause frame");
    assert!(replaced.is_none());
    let pause = db
        .get_file_pause_frame(pause_file)
        .expect("get pause")
        .expect("pause row");
    assert!(pause.user_generated);
    assert!(!poster.user_generated);

    let huge = db.evict_images(u64::MAX).expect("huge limit");
    assert!(huge.evicted.is_empty());
    assert_eq!(huge.remaining_bytes, 300);

    let first = db.evict_images(200).expect("evict to 200");
    assert_eq!(first.evicted.len(), 1);
    assert_eq!(first.evicted[0].id, poster.id);
    assert_eq!(first.evicted[0].local_path.as_deref(), Some("poster.jpg"));
    assert_eq!(first.remaining_bytes, 200);
    let poster_after = db.get_image(poster.id).expect("get").expect("record kept");
    assert!(poster_after.local_path.is_none());
    assert_eq!(poster_after.size_bytes, 0);
    assert_eq!(
        poster_after.remote_url.as_deref(),
        Some("https://example.invalid/poster.jpg")
    );
    assert!(db.get_image(backdrop.id).expect("get").is_some());

    let second = db.evict_images(0).expect("evict to 0");
    assert_eq!(second.evicted.len(), 1);
    assert_eq!(second.evicted[0].id, backdrop.id);
    assert_eq!(second.remaining_bytes, 0);
    let backdrop_after = db
        .get_image(backdrop.id)
        .expect("get")
        .expect("record kept");
    assert!(backdrop_after.local_path.is_none());
    assert_eq!(backdrop_after.size_bytes, 0);
    let pause_after = db.get_image(pause.id).expect("get").expect("pause kept");
    assert_eq!(pause_after.local_path.as_deref(), Some("pause.jpg"));
    assert_eq!(pause_after.size_bytes, 500);
    let paths = db.list_local_image_paths().expect("local paths");
    assert!(paths.contains(&"pause.jpg".to_string()));
    assert!(!paths.contains(&"poster.jpg".to_string()));
    assert!(!paths.contains(&"backdrop.jpg".to_string()));

    // A cleared entry can be downloaded again into the same record.
    let redownloaded = db
        .save_image(
            owner,
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/poster.jpg".to_string()),
                local_path: Some("cache/poster-new.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 120,
                last_used_at_epoch_sec: Some(30),
            },
        )
        .expect("redownload");
    assert_eq!(redownloaded.id, poster.id);
    assert_eq!(redownloaded.size_bytes, 120);
    assert_eq!(
        redownloaded.local_path.as_deref(),
        Some("cache/poster-new.jpg")
    );

    // Touching an image updates its last-used time.
    let touched = db
        .save_image(
            MediaRef::Movie(2),
            &ImageInput {
                kind: ImageKind::Logo,
                remote_url: Some("https://example.invalid/logo.png".to_string()),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 50,
                last_used_at_epoch_sec: Some(5),
            },
        )
        .expect("logo");
    assert!(db.touch_image(touched.id, 500).expect("touch"));
    let listed = db.list_images(MediaRef::Movie(2)).expect("list");
    assert_eq!(listed[0].last_used_at_epoch_sec, 500);
}

#[test]
fn scrape_show_details_adjacency_and_bulk_watch_marks() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "series-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("movie.mkv", file_meta(1000)),
            scanned("s01e01.mkv", file_meta(2000)),
            scanned("s01e02-e03.mkv", file_meta(3000)),
            scanned("unmatched.mkv", file_meta(4000)),
        ],
    );
    let movie_file = batch.new_file_ids[0];
    let ep1_file = batch.new_file_ids[1];
    let ep23_file = batch.new_file_ids[2];

    let mut movie_data = movie_scrape("Fictional Cast Movie", Some(1101));
    movie_data.people = vec![
        CreditInput {
            name: "Mina Hart".to_string(),
            tmdb_id: Some(5011),
            role: "cast".to_string(),
            department: None,
            character: Some("Captain".to_string()),
            order: 1,
        },
        CreditInput {
            name: "Owen Reed".to_string(),
            tmdb_id: Some(5012),
            role: "crew".to_string(),
            department: Some("Directing".to_string()),
            character: None,
            order: 0,
        },
    ];
    movie_data.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/poster".to_string()),
        local_path: Some("cache/poster.jpg".to_string()),
        width: Some(500),
        height: Some(750),
        size_bytes: 1200,
        last_used_at_epoch_sec: Some(100),
    }];
    let movie = db
        .test_write_movie_scrape(&[movie_file], &movie_data)
        .expect("write movie");
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie detail");
    assert_eq!(detail.movie.id, movie.id);
    assert_eq!(detail.versions.len(), 1);
    assert!(detail.versions[0].available);
    assert!(!detail.versions[0].manual_link);
    assert_eq!(detail.people.len(), 2);
    assert!(detail
        .people
        .iter()
        .any(|credit| credit.person.name == "Mina Hart"));
    assert!(detail.progress.is_none());
    assert_eq!(
        db.list_images(MediaRef::Movie(movie.id))
            .expect("images")
            .len(),
        1
    );

    let unmatched_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[3]],
            &movie_scrape("Needs A Match", None),
        )
        .expect("unmatched movie");
    assert_eq!(unmatched_movie.match_status, MatchStatus::Unmatched);
    let unmatched = db.get_unmatched_media().expect("unmatched");
    assert!(unmatched.movies.iter().any(|m| m.id == unmatched_movie.id));

    let mut show_data = show_scrape("Fictional Station", Some(2201));
    show_data.people = vec![CreditInput {
        name: "Mina Hart".to_string(),
        tmdb_id: Some(5011),
        role: "cast".to_string(),
        department: None,
        character: Some("Commander".to_string()),
        order: 1,
    }];
    let show = db.test_write_show_scrape(&show_data).expect("write show");
    let season = db
        .write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 1,
                title: Some("Arrival".to_string()),
                overview: None,
                images: vec![ImageInput {
                    kind: ImageKind::Backdrop,
                    remote_url: Some("https://example.invalid/season".to_string()),
                    local_path: None,
                    width: Some(1280),
                    height: Some(720),
                    size_bytes: 500,
                    last_used_at_epoch_sec: None,
                }],
            },
        )
        .expect("write season");
    assert_eq!(season.season_number, 1);
    let mut ep1_data = episode_scrape(1, "First Light", Some(3301));
    ep1_data.people = vec![CreditInput {
        name: "Tessa Voss".to_string(),
        tmdb_id: Some(5013),
        role: "cast".to_string(),
        department: None,
        character: Some("Pilot".to_string()),
        order: 2,
    }];
    let ep1 = test_write_episode_scrape(db, show.id, 1, &ep1_data, &[ep1_file]).expect("ep1");
    let ep2 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(2, "Second Orbit", Some(1002)))
        .expect("ep2 metadata");
    let ep3 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(3, "Third Orbit", Some(1003)))
        .expect("ep3 metadata");
    db.link_files(
        &[ep23_file],
        &FileTarget::Episodes(vec![ep2.id, ep3.id]),
        MatchOrigin::Auto,
    )
    .expect("link multi-episode file");

    let show_detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show");
    assert_eq!(show_detail.seasons.len(), 1);
    assert_eq!(show_detail.seasons[0].episodes.len(), 3);
    assert_eq!(show_detail.people.len(), 1);
    assert!(show_detail.seasons[0]
        .episodes
        .iter()
        .all(|episode| episode.available));
    assert_eq!(
        db.list_images(MediaRef::Season(season.id))
            .expect("images")
            .len(),
        1
    );

    let ep1_adj = db
        .get_adjacent_episodes(ep1.id, None)
        .expect("adj")
        .expect("exists");
    assert!(ep1_adj.previous.is_none());
    assert_eq!(ep1_adj.next.expect("next").id, ep2.id);
    let ep2_adj = db
        .get_adjacent_episodes(ep2.id, None)
        .expect("adj")
        .expect("exists");
    assert_eq!(ep2_adj.previous.expect("prev").id, ep1.id);
    assert_eq!(ep2_adj.next.expect("next").id, ep3.id);

    db.set_episode_progress(ep1.id, 500_000, 2_400_000, 40)
        .expect("ep progress");
    let show_detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show");
    assert_eq!(
        show_detail.seasons[0].episodes[0]
            .progress
            .as_ref()
            .expect("progress")
            .position_ms,
        500_000
    );

    assert_eq!(
        db.mark_season_watched(show.id, 1, true)
            .expect("season watch")
            .previous
            .len(),
        2
    );
    for id in [ep1.id, ep2.id, ep3.id] {
        assert!(
            db.get_episode_progress(id)
                .expect("progress")
                .expect("row")
                .watched
        );
    }
    assert!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .items
            .iter()
            .find(|item| item.media_type == MediaType::Show && item.id == show.id)
            .expect("show item")
            .watched
    );
    assert_eq!(
        db.mark_season_watched(show.id, 1, false)
            .expect("unwatch")
            .previous
            .len(),
        2
    );
    for id in [ep1.id, ep2.id, ep3.id] {
        assert!(db.get_episode_progress(id).expect("progress").is_none());
    }
    assert_eq!(
        db.mark_show_watched(show.id, true)
            .expect("show watch")
            .previous
            .len(),
        2
    );
    assert_eq!(
        db.mark_show_watched(show.id, false)
            .expect("show unwatch")
            .previous
            .len(),
        2
    );
}

#[test]
fn continue_watching_rules() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "home-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("short.mkv", file_meta(1000)),
            scanned("long.mkv", file_meta(1000)),
            scanned("watched.mkv", file_meta(1000)),
            scanned("s01e01.mkv", file_meta(1000)),
            scanned("s01e02.mkv", file_meta(1000)),
            scanned("s01e03.mkv", file_meta(1000)),
        ],
    );
    let short_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Short Open", Some(4001)),
        )
        .expect("short movie");
    let long_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[1]],
            &movie_scrape("Long Open", Some(4002)),
        )
        .expect("long movie");
    let watched_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[2]],
            &movie_scrape("Watched Movie", Some(4003)),
        )
        .expect("watched movie");
    let show = db
        .test_write_show_scrape(&show_scrape("Home Show", Some(4100)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[3]]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[4]]);
    let ep3 = add_episode(db, show.id, 1, 3, "Three", &[batch.new_file_ids[5]]);

    db.set_movie_progress(short_movie.id, 30_000, 600_000, 500)
        .expect("short progress");
    db.set_movie_progress(long_movie.id, 120_000, 600_000, 100)
        .expect("long progress");
    db.set_movie_progress(watched_movie.id, 590_000, 600_000, 400)
        .expect("watched progress");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.movie.as_ref().map(|m| m.id) != Some(short_movie.id)));
    assert!(items
        .iter()
        .any(|item| item.movie.as_ref().map(|m| m.id) == Some(long_movie.id)));
    assert!(items
        .iter()
        .all(|item| item.movie.as_ref().map(|m| m.id) != Some(watched_movie.id)));
    assert!(items
        .iter()
        .all(|item| item.episode.as_ref().map(|e| e.id) != Some(ep3.id)));

    // Finishing episode one surfaces episode two as next up.
    db.set_episode_progress(ep1.id, 2_280_000, 2_400_000, 50)
        .expect("finish ep1");
    let items = db.get_continue_watching(10).expect("continue");
    let show_items: Vec<_> = items.iter().filter(|item| item.show.is_some()).collect();
    assert_eq!(show_items.len(), 1);
    let next_episode = show_items[0].episode.as_ref().expect("episode");
    assert_eq!(next_episode.id, ep2.id);
    assert_eq!(show_items[0].position_ms, 0);

    // Episode two in progress has one entry for the show.
    db.set_episode_progress(ep2.id, 120_000, 2_400_000, 60)
        .expect("ep2 progress");
    let items = db.get_continue_watching(10).expect("continue");
    let show_items: Vec<_> = items.iter().filter(|item| item.show.is_some()).collect();
    assert_eq!(show_items.len(), 1);
    assert_eq!(show_items[0].episode.as_ref().expect("episode").id, ep2.id);
    assert_eq!(show_items[0].position_ms, 120_000);

    // Opening episode three for less than a minute keeps episode two listed.
    db.set_episode_progress(ep3.id, 10_000, 2_400_000, 70)
        .expect("ep3 just opened");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.episode.as_ref().map(|e| e.id) != Some(ep3.id)));
    let show_items: Vec<_> = items.iter().filter(|item| item.show.is_some()).collect();
    assert_eq!(show_items.len(), 1);
    assert_eq!(show_items[0].episode.as_ref().expect("episode").id, ep2.id);
}

#[test]
fn recently_added_and_long_unwatched() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let now = 1_800_000_000;
    let day = 86_400;
    let source = create_source(db, "home-order-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("old.mkv", file_meta(1000)),
            scanned("recent.mkv", file_meta(1000)),
            scanned("opened.mkv", file_meta(1000)),
            scanned("show.mkv", file_meta(1000)),
        ],
    );
    let old_unwatched = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Old Unwatched", Some(4201)),
        )
        .expect("old unwatched");
    let recent_unwatched = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[1]],
            &movie_scrape("Recent Unwatched", Some(4202)),
        )
        .expect("recent unwatched");
    let old_opened = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[2]],
            &movie_scrape("Old Opened", Some(4203)),
        )
        .expect("old opened");
    set_added_at(db, "movies", old_unwatched.id, now - 40 * day);
    set_added_at(db, "movies", recent_unwatched.id, now - 5 * day);
    set_added_at(db, "movies", old_opened.id, now - 50 * day);
    db.set_movie_progress(old_opened.id, 90_000, 600_000, now - 20 * day)
        .expect("opened progress");

    let show = db
        .test_write_show_scrape(&show_scrape("Old Show", Some(4204)))
        .expect("show");
    let _ep = add_episode(db, show.id, 1, 1, "Pilot", &[batch.new_file_ids[3]]);
    set_added_at(db, "shows", show.id, now - 35 * day);

    let recent = db.get_recently_added(10).expect("recent");
    assert_eq!(recent.len(), 4);
    assert_eq!(recent[0].media_type, MediaType::Movie);
    assert_eq!(recent[0].id, recent_unwatched.id);
    assert_eq!(recent[1].id, show.id);
    assert_eq!(recent[2].id, old_unwatched.id);

    let long = db.get_long_unwatched_at(30, now, 10).expect("long");
    let ids: Vec<(MediaType, u64)> = long.iter().map(|item| (item.media_type, item.id)).collect();
    assert_eq!(
        ids,
        vec![
            (MediaType::Movie, old_unwatched.id),
            (MediaType::Show, show.id)
        ]
    );
    assert!(long.iter().all(|item| item.id != old_opened.id));
    assert!(long.iter().all(|item| item.id != recent_unwatched.id));

    let long_60 = db.get_long_unwatched_at(60, now, 10).expect("long 60");
    assert!(long_60.is_empty());
}
