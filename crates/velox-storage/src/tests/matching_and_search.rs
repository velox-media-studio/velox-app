use super::*;

#[test]
fn manual_cross_type_match_clears_other_side_and_blocks_auto_links() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d1-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d1a.mkv", file_meta(100)),
            scanned("d1b.mkv", file_meta(100)),
        ],
    );
    let file_a = batch.new_file_ids[0];
    let file_b = batch.new_file_ids[1];
    let movie_a = db
        .test_write_movie_scrape(&[file_a], &movie_scrape("Fake Movie", Some(13001)))
        .expect("fake movie");
    db.set_movie_progress(movie_a.id, 120_000, 600_000, 100)
        .expect("movie progress");
    let show = db
        .test_write_show_scrape(&show_scrape("D1 Show", Some(13002)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[]);

    db.manual_match_episode(file_a, ep1.id)
        .expect("match file to episode");
    assert!(db.get_movie(movie_a.id).expect("movie").is_none());
    assert_eq!(
        db.get_episode_progress(ep1.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        120_000
    );
    let auto_outcome = db
        .write_movie_match(
            &[file_a],
            &movie_scrape("Fake Movie", Some(13001)),
            MatchOrigin::Auto,
        )
        .expect("auto scrape locked by episode");
    assert!(auto_outcome.item.is_none());
    assert_eq!(auto_outcome.skipped, vec![file_a]);
    assert_eq!(
        db.get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                media_type: Some(MediaType::Movie),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("movies")
        .total,
        0
    );

    let ep2 = test_write_episode_scrape(
        db,
        show.id,
        1,
        &episode_scrape(2, "Two", Some(13003)),
        &[file_b],
    )
    .expect("ep2");
    let auto_movie = db
        .test_write_movie_scrape(&[], &movie_scrape("Fake Movie", Some(13001)))
        .expect("target movie");
    db.manual_match_movie(file_a, auto_movie.id)
        .expect("match file to movie");
    assert!(db.get_episode(ep1.id).expect("ep1 gone").is_none());
    assert_eq!(
        db.get_movie_progress(auto_movie.id)
            .expect("movie progress")
            .expect("row")
            .position_ms,
        120_000
    );
    let detail = db
        .get_movie_detail(auto_movie.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 1);
    assert!(detail.versions[0].manual_link);

    // A manually matched file is skipped by auto episode writing.
    let auto_ep = db
        .write_show_match(
            &[ShowFile {
                file_id: file_a,
                season_number: 1,
                episode_numbers: vec![3],
            }],
            &show_scrape("D1 Show", Some(13002)),
            MatchOrigin::Auto,
        )
        .expect("auto episode locked");
    assert!(auto_ep.skipped.contains(&file_a));
    let show_detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show");
    assert!(show_detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .all(|item| item.episode.episode_number != 3));
    assert!(db.get_episode(ep2.id).expect("ep2").is_some());
}

#[test]
fn unmatched_list_only_contains_items_with_visible_files() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d2-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d2movie.mkv", file_meta(100)),
            scanned("d2ep.mkv", file_meta(100)),
        ],
    );
    let with_file = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Unmatched With File", None),
        )
        .expect("movie with file");
    let without_file = db
        .test_write_movie_scrape(&[], &movie_scrape("Unmatched No File", None))
        .expect("movie without file");
    let show = db
        .test_write_show_scrape(&show_scrape("Unmatched Show", None))
        .expect("show");
    let ep = test_write_episode_scrape(
        db,
        show.id,
        1,
        &episode_scrape(1, "Unmatched Episode", None),
        &[batch.new_file_ids[1]],
    )
    .expect("episode");
    let empty_show = db
        .test_write_show_scrape(&show_scrape("Empty Show", None))
        .expect("empty show");
    let _empty_ep = test_write_episode_scrape(
        db,
        empty_show.id,
        1,
        &episode_scrape(1, "No File Episode", None),
        &[],
    )
    .expect("empty episode");

    let unmatched = db.get_unmatched_media().expect("unmatched");
    assert!(unmatched.movies.iter().any(|m| m.id == with_file.id));
    assert!(unmatched.movies.iter().all(|m| m.id != without_file.id));
    assert!(unmatched.shows.iter().any(|s| s.id == show.id));
    assert!(unmatched.shows.iter().all(|s| s.id != empty_show.id));
    assert!(unmatched.episodes.iter().any(|e| e.id == ep.id));
    assert!(unmatched
        .episodes
        .iter()
        .all(|e| e.episode_number != 1 || e.show_id != empty_show.id));

    db.delete_source(source.id).expect("delete source");
    let unmatched = db.get_unmatched_media().expect("unmatched after delete");
    assert!(unmatched.movies.is_empty());
    assert!(unmatched.shows.is_empty());
    assert!(unmatched.episodes.is_empty());
}

#[test]
fn manual_match_show_moves_files_episodes_and_progress() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d3-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d3s1e1.mkv", file_meta(100)),
            scanned("d3s2e5.mkv", file_meta(100)),
        ],
    );
    let source_show = db
        .test_write_show_scrape(&show_scrape("Source Show", Some(13101)))
        .expect("source show");
    let s1e1 = add_episode(
        db,
        source_show.id,
        1,
        1,
        "Source S1E1",
        &[batch.new_file_ids[0]],
    );
    let s2e5 = add_episode(
        db,
        source_show.id,
        2,
        5,
        "Source S2E5",
        &[batch.new_file_ids[1]],
    );
    db.set_episode_progress(s1e1.id, 120_000, 2_400_000, 100)
        .expect("source progress");
    let target_show = db
        .test_write_show_scrape(&show_scrape("Target Show", Some(13102)))
        .expect("target show");
    let target_existing = add_episode(db, target_show.id, 1, 1, "Existing S1E1", &[]);

    let target_scrape = show_scrape("Target Show", Some(13102));
    let outcome = db
        .write_show_match(
            &[
                ShowFile {
                    file_id: batch.new_file_ids[0],
                    season_number: 1,
                    episode_numbers: vec![1],
                },
                ShowFile {
                    file_id: batch.new_file_ids[1],
                    season_number: 2,
                    episode_numbers: vec![5],
                },
            ],
            &target_scrape,
            MatchOrigin::Manual,
        )
        .expect("match shows");
    assert_eq!(outcome.linked.len(), 2);
    assert!(db.get_show(source_show.id).expect("source gone").is_none());
    assert!(db.get_episode(s2e5.id).expect("old ep gone").is_none());
    let target = db
        .get_show(target_show.id)
        .expect("target")
        .expect("exists");
    assert_eq!(target.match_status, MatchStatus::Manual);
    let detail = db
        .get_show_detail(target_show.id)
        .expect("detail")
        .expect("show");
    let episodes: Vec<_> = detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .collect();
    let matched_s1e1 = episodes
        .iter()
        .find(|item| item.episode.season_number == 1 && item.episode.episode_number == 1)
        .expect("existing s1e1");
    assert_eq!(matched_s1e1.episode.id, target_existing.id);
    assert_eq!(matched_s1e1.episode.title, "Existing S1E1");
    let new_s2e5 = episodes
        .iter()
        .find(|item| item.episode.season_number == 2 && item.episode.episode_number == 5)
        .expect("created s2e5");
    assert_eq!(new_s2e5.episode.title, "");
    assert_eq!(new_s2e5.episode.tmdb_id, None);
    assert_eq!(new_s2e5.episode.match_status, MatchStatus::Unmatched);
    assert!(new_s2e5.available);
    assert_eq!(
        db.get_episode_progress(target_existing.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        120_000
    );
    let filled = db
        .write_episode_scrape(
            target_show.id,
            2,
            &episode_scrape(5, "Filled S2E5", Some(13105)),
        )
        .expect("fill placeholder");
    assert_eq!(filled.title, "Filled S2E5");
    assert_eq!(filled.tmdb_id, Some(13105));

    // Auto episode matching cannot move a manually matched file.
    let mut auto_ep = episode_scrape(9, "Wrong Episode", Some(13109));
    auto_ep.episode_number = 9;
    let auto_outcome = db
        .write_show_match(
            &[ShowFile {
                file_id: batch.new_file_ids[0],
                season_number: 1,
                episode_numbers: vec![9],
            }],
            &target_scrape,
            MatchOrigin::Auto,
        )
        .expect("auto locked");
    assert!(auto_outcome.skipped.contains(&batch.new_file_ids[0]));
    let detail = db
        .get_show_detail(target_show.id)
        .expect("detail")
        .expect("show");
    let target_ep1 = detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .find(|item| item.episode.season_number == 1 && item.episode.episode_number == 1)
        .expect("ep1");
    assert!(target_ep1.available);
    assert!(detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .all(|item| !(item.episode.season_number == 1 && item.episode.episode_number == 9)));
}

#[test]
fn set_file_episodes_replaces_auto_links_and_keeps_manual_links() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d4-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d4main.mkv", file_meta(100)),
            scanned("d4keep1.mkv", file_meta(100)),
            scanned("d4keep2.mkv", file_meta(100)),
            scanned("d4keep3.mkv", file_meta(100)),
        ],
    );
    let file_id = batch.new_file_ids[0];
    let show = db
        .test_write_show_scrape(&show_scrape("D4 Show", Some(13200)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[1]]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[2]]);
    let _ep3 = add_episode(db, show.id, 1, 3, "Three", &[batch.new_file_ids[3]]);
    db.link_files(
        &[file_id],
        &FileTarget::Episodes(vec![ep1.id]),
        MatchOrigin::Auto,
    )
    .expect("auto ep1");
    db.link_files(
        &[file_id],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("auto ep2");
    let links: Vec<i64> = {
        let conn = db.read_conn().expect("read");
        let mut stmt = conn
            .prepare("SELECT episode_id FROM episode_files WHERE file_id = ?1 ORDER BY episode_id")
            .expect("prepare links");
        let rows = stmt
            .query_map(params![file_id as i64], |row| row.get(0))
            .expect("query links");
        let mut list = Vec::new();
        for row in rows {
            list.push(row.expect("link row"));
        }
        list
    };
    assert_eq!(links, vec![ep2.id as i64]);

    db.manual_match_episode(file_id, ep1.id)
        .expect("manual ep1");
    let state: String = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT match_state FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("state");
    assert_eq!(state, "manual");
    // Auto linking skips manual files, keeping the manual link.
    db.link_files(
        &[file_id],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("auto skipped");
    let links: Vec<i64> = {
        let conn = db.read_conn().expect("read");
        let mut stmt = conn
            .prepare("SELECT episode_id FROM episode_files WHERE file_id = ?1 ORDER BY episode_id")
            .expect("prepare links");
        let rows = stmt
            .query_map(params![file_id as i64], |row| row.get(0))
            .expect("query links");
        let mut list = Vec::new();
        for row in rows {
            list.push(row.expect("link row"));
        }
        list
    };
    assert_eq!(links, vec![ep1.id as i64]);

    db.restore_auto_match(&[file_id]).expect("restore auto");
    db.link_files(
        &[file_id],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("auto ep2");
    let links: Vec<i64> = {
        let conn = db.read_conn().expect("read");
        let mut stmt = conn
            .prepare("SELECT episode_id FROM episode_files WHERE file_id = ?1 ORDER BY episode_id")
            .expect("prepare links");
        let rows = stmt
            .query_map(params![file_id as i64], |row| row.get(0))
            .expect("query links");
        let mut list = Vec::new();
        for row in rows {
            list.push(row.expect("link row"));
        }
        list
    };
    assert_eq!(links, vec![ep2.id as i64]);
}

#[test]
fn split_movie_does_not_copy_old_metadata_or_images() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d5-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d5a.mkv", file_meta(100)),
            scanned("d5b.mkv", file_meta(100)),
            scanned("d5c.mkv", file_meta(100)),
        ],
    );
    let mut scrape = movie_scrape("Split Poster", Some(13301));
    scrape.images = vec![
        ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/poster.jpg".to_string()),
            local_path: Some("cache/poster.jpg".to_string()),
            width: Some(300),
            height: Some(450),
            size_bytes: 500,
            last_used_at_epoch_sec: Some(100),
        },
        ImageInput {
            kind: ImageKind::PauseFrame,
            remote_url: None,
            local_path: Some("cache/pause.jpg".to_string()),
            width: Some(1920),
            height: Some(1080),
            size_bytes: 700,
            last_used_at_epoch_sec: Some(100),
        },
    ];
    let movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("movie");
    db.link_files(
        &[batch.new_file_ids[1]],
        &FileTarget::Movie(movie.id),
        MatchOrigin::Manual,
    )
    .expect("merge");
    let split = db
        .split_movie(
            movie.id,
            &[batch.new_file_ids[1]],
            "Clean Split",
            Some(1999),
        )
        .expect("split");
    assert_eq!(split.title, "Clean Split");
    assert_eq!(split.year, Some(1999));
    assert_eq!(split.tmdb_id, None);
    assert_eq!(split.imdb_id, None);
    assert_eq!(split.overview, None);
    assert_eq!(split.match_status, MatchStatus::Unmatched);
    let images = db.list_images(MediaRef::Movie(split.id)).expect("images");
    assert!(images.is_empty());
    let credits: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM credits WHERE media_type = 'movie' AND media_id = ?1",
            params![split.id as i64],
            |row| row.get(0),
        )
        .expect("credits");
    assert_eq!(credits, 0);
    let _ = batch.new_file_ids[2];
}

#[test]
fn disabled_source_files_are_invisible_everywhere_and_restore() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "d6-a");
    let source_b = create_source(db, "d6-b");
    let batch_a = scan_files(db, source_a.id, &[scanned("d6a.mkv", file_meta(100))]);
    let movie_a = db
        .test_write_movie_scrape(
            &[batch_a.new_file_ids[0]],
            &movie_scrape("Visible A", Some(13401)),
        )
        .expect("movie a");
    let batch_b = scan_files(
        db,
        source_b.id,
        &[
            scanned("d6movie.mkv", file_meta(100)),
            scanned("d6e1.mkv", file_meta(100)),
            scanned("d6e2.mkv", file_meta(100)),
        ],
    );
    let movie_b = db
        .test_write_movie_scrape(
            &[batch_b.new_file_ids[0]],
            &movie_scrape("Hidden B", Some(13402)),
        )
        .expect("movie b");
    db.set_movie_progress(movie_b.id, 120_000, 600_000, 100)
        .expect("movie b progress");
    let show = db
        .test_write_show_scrape(&show_scrape("Hidden Show", Some(13403)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "Hidden One", &[batch_b.new_file_ids[1]]);
    let ep2 = add_episode(db, show.id, 1, 2, "Hidden Two", &[batch_b.new_file_ids[2]]);
    db.set_episode_progress(ep1.id, 120_000, 2_400_000, 100)
        .expect("ep1 progress");

    db.remove_source(source_b.id).expect("remove");
    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("page");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id, movie_a.id);
    assert_eq!(
        db.get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                source_id: Some(source_b.id),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("source filter")
        .total,
        0
    );
    let facets = db.get_library_facets().expect("facets");
    assert!(facets
        .sources
        .iter()
        .all(|item| item.source_id != source_b.id));
    assert_eq!(
        facets
            .types
            .iter()
            .find(|facet| facet.value == "movie")
            .map(|facet| facet.count),
        Some(1)
    );
    assert_eq!(
        facets
            .types
            .iter()
            .find(|facet| facet.value == "show")
            .map(|facet| facet.count),
        Some(0)
    );
    let search = db.find("hidden", 10).expect("search");
    assert!(search
        .media
        .iter()
        .all(|hit| hit.id != movie_b.id && hit.id != show.id));
    let detail = db
        .get_movie_detail(movie_b.id)
        .expect("detail")
        .expect("movie");
    assert!(detail.versions.is_empty());
    let progress = db
        .get_movie_progress(movie_b.id)
        .expect("progress")
        .expect("kept");
    assert_eq!(progress.position_ms, 120_000);
    let show_detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show");
    assert!(show_detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .all(|episode| !episode.available));
    assert!(db
        .get_adjacent_episodes(ep1.id, None)
        .expect("adjacent")
        .expect("exists")
        .next
        .is_none());
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.movie.as_ref().map(|m| m.id) != Some(movie_b.id)));
    assert!(items
        .iter()
        .all(|item| item.episode.as_ref().map(|e| e.id) != Some(ep1.id)));
    let recent = db.get_recently_added(10).expect("recent");
    assert!(recent.iter().all(|item| {
        !(item.media_type == MediaType::Movie && item.id == movie_b.id)
            && !(item.media_type == MediaType::Show && item.id == show.id)
    }));
    let missing: Option<i64> = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
            params![batch_b.new_file_ids[0] as i64],
            |row| row.get(0),
        )
        .expect("missing row");
    assert!(missing.is_none());

    let restored = db
        .create_source(&source_input("d6-b", SourceKind::Local))
        .expect("restore");
    assert_eq!(restored.id, source_b.id);
    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("page restored");
    assert_eq!(page.total, 3);
    let detail = db
        .get_movie_detail(movie_b.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 1);
    let adjacent = db
        .get_adjacent_episodes(ep1.id, None)
        .expect("adjacent restored")
        .expect("exists");
    assert_eq!(adjacent.next.expect("next").id, ep2.id);
    let search = db.find("hidden", 10).expect("search restored");
    assert!(search.media.iter().any(|hit| hit.id == movie_b.id));
    assert!(!db
        .get_continue_watching(10)
        .expect("continue restored")
        .iter()
        .all(|item| item.movie.as_ref().map(|m| m.id) != Some(movie_b.id)));
}

#[test]
fn image_save_dedupes_by_owner_kind_and_remote_url() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let owner = MediaRef::Movie(10);
    let input = ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/p1.jpg".to_string()),
        local_path: Some("cache/a.jpg".to_string()),
        width: Some(300),
        height: Some(450),
        size_bytes: 100,
        last_used_at_epoch_sec: Some(10),
    };
    let first = db.save_image(owner, &input).expect("first");
    let mut second_input = input.clone();
    second_input.local_path = Some("cache/b.jpg".to_string());
    second_input.size_bytes = 250;
    let second = db.save_image(owner, &second_input).expect("second");
    assert_eq!(first.id, second.id);
    assert_eq!(second.local_path.as_deref(), Some("cache/b.jpg"));
    assert_eq!(second.size_bytes, 250);
    assert_eq!(db.list_images(owner).expect("images").len(), 1);

    let mut other_remote = input.clone();
    other_remote.remote_url = Some("https://example.invalid/p2.jpg".to_string());
    other_remote.local_path = Some("cache/c.jpg".to_string());
    let third = db.save_image(owner, &other_remote).expect("third");
    assert_ne!(third.id, first.id);
    assert_eq!(db.list_images(owner).expect("images").len(), 2);

    let mut other_kind = input.clone();
    other_kind.kind = ImageKind::Backdrop;
    let fourth = db.save_image(owner, &other_kind).expect("fourth");
    assert_ne!(fourth.id, first.id);
    assert_eq!(db.list_images(owner).expect("images").len(), 3);
}

#[test]
fn image_local_paths_must_be_relative_without_parent_segments() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let base = ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/x.jpg".to_string()),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 10,
        last_used_at_epoch_sec: None,
    };
    for bad in [
        "/absolute/poster.jpg",
        "\\\\server\\share\\poster.jpg",
        "C:\\cache\\poster.jpg",
        "C:/cache/poster.jpg",
        "../poster.jpg",
        "cache/../poster.jpg",
        "cache\\..\\poster.jpg",
        "",
    ] {
        let mut input = base.clone();
        input.local_path = Some(bad.to_string());
        let result = db.save_image(MediaRef::Movie(20), &input);
        assert!(
            matches!(result, Err(StorageError::InvalidData(_))),
            "expected rejection for {bad:?}"
        );
    }
    let mut good = base.clone();
    good.local_path = Some("cache/sub/poster.jpg".to_string());
    assert!(db.save_image(MediaRef::Movie(20), &good).is_ok());
}

#[test]
fn rescrape_replaces_same_kind_images_and_keeps_user_frames() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "e4-source");
    let batch = scan_files(db, source.id, &[scanned("e4.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let mut scrape = movie_scrape("Image Movie", Some(14001));
    scrape.images = vec![
        ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/old-poster.jpg".to_string()),
            local_path: Some("cache/old-poster.jpg".to_string()),
            width: Some(300),
            height: Some(450),
            size_bytes: 100,
            last_used_at_epoch_sec: Some(10),
        },
        ImageInput {
            kind: ImageKind::Backdrop,
            remote_url: Some("https://example.invalid/backdrop.jpg".to_string()),
            local_path: Some("cache/backdrop.jpg".to_string()),
            width: Some(1280),
            height: Some(720),
            size_bytes: 200,
            last_used_at_epoch_sec: Some(10),
        },
    ];
    let movie = db
        .test_write_movie_scrape(&[file_id], &scrape)
        .expect("movie");
    let old_images = db.list_images(MediaRef::Movie(movie.id)).expect("images");
    let old_poster = old_images
        .iter()
        .find(|image| image.kind == ImageKind::Poster)
        .expect("old poster");
    let old_backdrop = old_images
        .iter()
        .find(|image| image.kind == ImageKind::Backdrop)
        .expect("old backdrop");
    db.save_pause_frame(file_id, "cache/pause.jpg", Some(1920), Some(1080), 500)
        .expect("pause");
    let pause = db
        .get_file_pause_frame(file_id)
        .expect("get pause")
        .expect("pause row");

    let mut rescrape = movie_scrape("Image Movie", Some(14001));
    rescrape.images = vec![
        ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/new-poster.jpg".to_string()),
            local_path: Some("cache/new-poster.jpg".to_string()),
            width: Some(300),
            height: Some(450),
            size_bytes: 120,
            last_used_at_epoch_sec: Some(20),
        },
        ImageInput {
            kind: ImageKind::Backdrop,
            remote_url: Some("https://example.invalid/backdrop.jpg".to_string()),
            local_path: Some("cache/backdrop.jpg".to_string()),
            width: Some(1280),
            height: Some(720),
            size_bytes: 210,
            last_used_at_epoch_sec: Some(20),
        },
        ImageInput {
            kind: ImageKind::Still,
            remote_url: Some("https://example.invalid/still.jpg".to_string()),
            local_path: None,
            width: Some(1280),
            height: Some(720),
            size_bytes: 0,
            last_used_at_epoch_sec: None,
        },
    ];
    db.test_write_movie_scrape(&[file_id], &rescrape)
        .expect("rescrape");
    let images = db.list_images(MediaRef::Movie(movie.id)).expect("images");
    assert!(images.iter().all(|image| image.id != old_poster.id));
    assert!(images.iter().any(|image| image.id == old_backdrop.id));
    assert!(images.iter().all(|image| image.id != pause.id));
    assert_eq!(
        db.get_pause_frame(MediaRef::File(file_id))
            .expect("pause frame")
            .expect("pause")
            .id,
        pause.id
    );
    let posters: Vec<_> = images
        .iter()
        .filter(|image| image.kind == ImageKind::Poster)
        .collect();
    assert_eq!(posters.len(), 1);
    assert_eq!(
        posters[0].remote_url.as_deref(),
        Some("https://example.invalid/new-poster.jpg")
    );
    assert_eq!(
        images
            .iter()
            .find(|image| image.kind == ImageKind::Backdrop)
            .expect("backdrop")
            .size_bytes,
        210
    );
    assert!(images.iter().any(|image| image.kind == ImageKind::Still));
    let paths = db.list_local_image_paths().expect("local paths");
    assert!(paths.contains(&"cache/new-poster.jpg".to_string()));
    assert!(paths.contains(&"cache/pause.jpg".to_string()));
    assert!(!paths.contains(&"cache/old-poster.jpg".to_string()));
}

#[test]
fn source_address_with_password_is_rejected_while_username_is_allowed() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let mut input = source_input("secret-share", SourceKind::Smb);
    input.address = "smb://user:secret@example.invalid/share".to_string();
    let result = db.create_source(&input);
    assert!(matches!(result, Err(StorageError::InvalidData(_))));
    assert!(db.list_sources().expect("list").is_empty());

    input.address = "smb://user@example.invalid/share".to_string();
    let created = db.create_source(&input).expect("username allowed");
    assert_eq!(created.address, "smb://user@example.invalid/share");

    let mut update = input.clone();
    update.address = "smb://user:newsecret@example.invalid/share".to_string();
    let result = db.update_source(created.id, &update);
    assert!(matches!(result, Err(StorageError::InvalidData(_))));
    let stored = db
        .get_source(created.id)
        .expect("get")
        .expect("source exists");
    assert_eq!(stored.address, "smb://user@example.invalid/share");
}

#[test]
fn search_people_only_returns_people_with_visible_works() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f2-source");
    let batch = scan_files(db, source.id, &[scanned("f2.mkv", file_meta(100))]);
    let mut scrape = movie_scrape("F2 Movie", Some(15001));
    scrape.people = vec![CreditInput {
        name: "Mira Fenn".to_string(),
        tmdb_id: Some(15002),
        role: "cast".to_string(),
        department: None,
        character: Some("Lead".to_string()),
        order: 1,
    }];
    let _movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("movie");
    let found = db.find("mira fenn", 10).expect("search");
    assert!(found.people.iter().any(|person| person.name == "Mira Fenn"));
    assert!(found
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.title == "F2 Movie"));

    db.delete_source(source.id).expect("delete source");
    let found = db.find("mira fenn", 10).expect("search hidden");
    assert!(found.people.is_empty());
    assert!(found.media.is_empty());
}

#[test]
fn library_sorts_null_year_rating_and_last_played_last() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f3-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("f3a.mkv", file_meta(100)),
            scanned("f3b.mkv", file_meta(100)),
            scanned("f3c.mkv", file_meta(100)),
        ],
    );
    let mut with_values = movie_scrape("With Values", Some(15101));
    with_values.year = Some(2020);
    with_values.rating = Some(8.0);
    let with_values = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &with_values)
        .expect("with values");
    let mut no_values = movie_scrape("No Values", Some(15102));
    no_values.year = None;
    no_values.rating = None;
    let no_values = db
        .test_write_movie_scrape(&[batch.new_file_ids[1]], &no_values)
        .expect("no values");
    let mut played = movie_scrape("Played Later", Some(15103));
    played.year = Some(2022);
    played.rating = Some(6.0);
    let played = db
        .test_write_movie_scrape(&[batch.new_file_ids[2]], &played)
        .expect("played");
    db.set_movie_progress(with_values.id, 100_000, 600_000, 100)
        .expect("progress a");
    db.set_movie_progress(played.id, 100_000, 600_000, 200)
        .expect("progress c");

    for (sort, direction) in [
        (LibrarySort::Year, SortDirection::Asc),
        (LibrarySort::Year, SortDirection::Desc),
        (LibrarySort::Rating, SortDirection::Asc),
        (LibrarySort::Rating, SortDirection::Desc),
        (LibrarySort::LastPlayed, SortDirection::Asc),
        (LibrarySort::LastPlayed, SortDirection::Desc),
    ] {
        let page = db
            .get_library_page(&LibraryQuery {
                sort,
                direction,
                limit: 10,
                ..Default::default()
            })
            .expect("sorted page");
        let last = page.items.last().expect("items");
        assert_eq!(
            last.id, no_values.id,
            "null must sort last for {sort:?} {direction:?}"
        );
    }
    let played_desc = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::LastPlayed,
            direction: SortDirection::Desc,
            limit: 10,
            ..Default::default()
        })
        .expect("played desc");
    assert_eq!(played_desc.items[0].id, played.id);
}

#[test]
fn search_ignores_accents_without_breaking_japanese_or_korean() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f4-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("f4a.mkv", file_meta(100)),
            scanned("f4b.mkv", file_meta(100)),
            scanned("f4c.mkv", file_meta(100)),
        ],
    );
    let mut accent_movie = movie_scrape("Amélie of Northwind", Some(15201));
    accent_movie.original_title = Some("Étoile du Nord".to_string());
    let accent_movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &accent_movie)
        .expect("accent movie");
    let japanese_show = db
        .test_write_show_scrape(&show_scrape("ガラスの庭", Some(15202)))
        .expect("japanese show");
    add_episode(
        db,
        japanese_show.id,
        1,
        1,
        "第一話",
        &[batch.new_file_ids[1]],
    );
    let korean_show = db
        .test_write_show_scrape(&show_scrape("하늘의 노래", Some(15203)))
        .expect("korean show");
    add_episode(
        db,
        korean_show.id,
        1,
        1,
        "첫 번째",
        &[batch.new_file_ids[2]],
    );

    let accent = db.find("amelie", 10).expect("accent search");
    assert!(accent
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == accent_movie.id));
    let original_accent = db.find("etoile", 10).expect("original accent search");
    assert!(original_accent
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == accent_movie.id));
    let japanese = db.find("ガラス", 10).expect("japanese search");
    assert!(japanese
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == japanese_show.id));
    let korean = db.find("하늘", 10).expect("korean search");
    assert!(korean
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == korean_show.id));
}

#[test]
fn rescrape_preserves_unchanged_movie_file_added_time() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f5-source");
    let batch = scan_files(db, source.id, &[scanned("f5.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let movie = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("F5 Movie", Some(15301)))
        .expect("movie");
    {
        let conn = db.write_conn().expect("write");
        conn.execute(
            "UPDATE movie_files SET added_at_epoch_sec = 123 WHERE file_id = ?1",
            params![file_id as i64],
        )
        .expect("pin added_at");
    }
    db.test_write_movie_scrape(&[file_id], &movie_scrape("F5 Movie Updated", Some(15301)))
        .expect("rescrape");
    let added_at: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT added_at_epoch_sec FROM movie_files WHERE file_id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("added_at");
    assert_eq!(added_at, 123);
    assert_eq!(
        db.get_movie(movie.id)
            .expect("movie")
            .expect("exists")
            .title,
        "F5 Movie Updated"
    );
}

#[test]
fn folder_browse_returns_direct_files_with_matches_progress_and_index() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f6-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("Movies/Action/one.mkv", file_meta(100)),
            scanned("Movies/Action/ep.mkv", file_meta(100)),
            scanned("Movies/Action/raw.mkv", file_meta(100)),
            scanned("Movies/Action/Sub/deep.mkv", file_meta(100)),
            scanned("Movies/Other/other.mkv", file_meta(100)),
        ],
    );
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Action One", Some(15401)),
        )
        .expect("movie");
    db.set_movie_progress(movie.id, 120_000, 600_000, 100)
        .expect("movie progress");
    let show = db
        .test_write_show_scrape(&show_scrape("Folder Show", Some(15402)))
        .expect("show");
    let episode = add_episode(
        db,
        show.id,
        1,
        1,
        "Folder Episode",
        &[batch.new_file_ids[1]],
    );
    db.set_episode_progress(episode.id, 2_280_000, 2_400_000, 100)
        .expect("episode progress");
    db.set_file_progress(batch.new_file_ids[2], 90_000, 600_000, 100)
        .expect("file progress");
    db.mark_file_watched(batch.new_file_ids[2], true)
        .expect("file watched");

    let files = db.list_folder(source.id, "Movies/Action").expect("folder");
    assert_eq!(files.len(), 3);
    assert!(files.iter().all(|file| !file.locator.contains("/Sub/")));
    assert!(files
        .iter()
        .all(|file| file.locator != "/Movies/Other/other.mkv"));
    let one = files
        .iter()
        .find(|file| file.locator.ends_with("/one.mkv"))
        .expect("one");
    assert_eq!(one.movie_id, Some(movie.id));
    assert_eq!(one.movie_title.as_deref(), Some("Action One"));
    assert_eq!(
        one.progress.as_ref().expect("progress").position_ms,
        120_000
    );
    assert!(!one.watched);
    let ep = files
        .iter()
        .find(|file| file.locator.ends_with("/ep.mkv"))
        .expect("ep");
    assert_eq!(ep.episode_id, Some(episode.id));
    assert_eq!(ep.episode_title.as_deref(), Some("Folder Episode"));
    assert!(ep.watched);
    let raw = files
        .iter()
        .find(|file| file.locator.ends_with("/raw.mkv"))
        .expect("raw");
    assert!(raw.movie_id.is_none());
    assert!(raw.episode_id.is_none());
    assert!(raw.watched);
    assert_eq!(raw.progress.as_ref().expect("progress").position_ms, 0);

    let trailing = db
        .list_folder(source.id, "Movies/Action/")
        .expect("trailing slash");
    assert_eq!(trailing.len(), 3);
    let other = db
        .list_folder(source.id, "Movies/Other")
        .expect("other folder");
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].movie_id, None);

    let plan = explain_plan(
        db,
        crate::folder::FOLDER_FILES_SQL,
        &[
            rusqlite::types::Value::Integer(source.id as i64),
            rusqlite::types::Value::Text("Movies/Action".to_string()),
        ],
    );
    println!("folder plan: {plan:?}");
    assert!(plan.iter().any(|line| line.contains("idx_files_folder")));

    db.remove_source(source.id).expect("remove");
    assert!(db
        .list_folder(source.id, "Movies/Action")
        .expect("removed folder")
        .is_empty());
}
