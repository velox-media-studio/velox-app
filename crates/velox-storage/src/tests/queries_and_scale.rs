use super::*;

#[test]
fn library_filters_sort_pagination_and_facets() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "library-a");
    let source_b = create_source(db, "library-b");

    let batch_a = scan_files(
        db,
        source_a.id,
        &[
            scanned(
                "alpha.mkv",
                file_meta_video(100, 1920, 1080, HdrFormat::Sdr),
            ),
            scanned(
                "beta.mkv",
                file_meta_video(200, 3840, 2160, HdrFormat::Hdr10),
            ),
        ],
    );
    db.write_file_probe(
        batch_a.new_file_ids[0],
        &probe_meta(1920, 1080, HdrFormat::Sdr),
    )
    .expect("probe alpha");
    db.write_file_probe(
        batch_a.new_file_ids[1],
        &probe_meta(3840, 2160, HdrFormat::Hdr10),
    )
    .expect("probe beta");
    let mut alpha_scrape = movie_scrape("Alpha", Some(5101));
    alpha_scrape.year = Some(2001);
    alpha_scrape.rating = Some(8.5);
    alpha_scrape.genres = vec!["Drama".to_string(), "Comedy".to_string()];
    let alpha = db
        .test_write_movie_scrape(&[batch_a.new_file_ids[0]], &alpha_scrape)
        .expect("alpha");
    set_added_at(db, "movies", alpha.id, 100);

    let mut beta_scrape = movie_scrape("Beta", Some(5102));
    beta_scrape.year = Some(2010);
    beta_scrape.rating = Some(6.0);
    beta_scrape.genres = vec!["Drama".to_string()];
    let beta = db
        .test_write_movie_scrape(&[batch_a.new_file_ids[1]], &beta_scrape)
        .expect("beta");
    set_added_at(db, "movies", beta.id, 200);
    db.set_movie_progress(beta.id, 300_000, 600_000, 500)
        .expect("beta playback");
    db.mark_movie_watched(beta.id, true).expect("watch beta");

    let batch_b = scan_files(
        db,
        source_b.id,
        &[
            scanned("gamma.mkv", file_meta_video(300, 1280, 720, HdrFormat::Sdr)),
            scanned(
                "delta.mkv",
                file_meta_video(400, 1920, 1080, HdrFormat::Hdr10),
            ),
        ],
    );
    db.write_file_probe(
        batch_b.new_file_ids[0],
        &probe_meta(1280, 720, HdrFormat::Sdr),
    )
    .expect("probe gamma");
    db.write_file_probe(
        batch_b.new_file_ids[1],
        &probe_meta(1920, 1080, HdrFormat::Hdr10),
    )
    .expect("probe delta");
    let mut gamma_scrape = movie_scrape("Gamma", Some(5103));
    gamma_scrape.year = Some(2022);
    gamma_scrape.rating = Some(9.1);
    gamma_scrape.genres = vec!["Horror".to_string()];
    let gamma = db
        .test_write_movie_scrape(&[batch_b.new_file_ids[0]], &gamma_scrape)
        .expect("gamma");
    set_added_at(db, "movies", gamma.id, 300);

    let mut delta_scrape = show_scrape("Delta Show", Some(5104));
    delta_scrape.year = Some(2015);
    delta_scrape.rating = Some(8.1);
    delta_scrape.genres = vec!["Drama".to_string()];
    let delta = db.test_write_show_scrape(&delta_scrape).expect("delta");
    add_episode(
        db,
        delta.id,
        1,
        1,
        "Delta Pilot",
        &[batch_b.new_file_ids[1]],
    );
    set_added_at(db, "shows", delta.id, 400);

    let all = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            offset: 0,
            ..Default::default()
        })
        .expect("all");
    assert_eq!(all.total, 4);
    assert_eq!(
        all.items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Delta Show", "Gamma", "Beta", "Alpha"]
    );

    let query = |filter: LibraryFilter| LibraryQuery {
        filter,
        sort: LibrarySort::AddedAt,
        direction: SortDirection::Desc,
        limit: 50,
        offset: 0,
        poster_badges: false,
    };
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            media_type: Some(MediaType::Movie),
            ..Default::default()
        }))
        .expect("movies")
        .total,
        3
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            source_id: Some(source_a.id),
            ..Default::default()
        }))
        .expect("source a")
        .total,
        2
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            watched: Some(true),
            ..Default::default()
        }))
        .expect("watched")
        .total,
        1
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            genre: Some("drama".to_string()),
            ..Default::default()
        }))
        .expect("genre")
        .total,
        3
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            year_min: Some(2005),
            year_max: Some(2016),
            ..Default::default()
        }))
        .expect("years")
        .total,
        2
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            resolution: Some(ResolutionBucket::Uhd4k),
            ..Default::default()
        }))
        .expect("4k")
        .total,
        1
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            resolution: Some(ResolutionBucket::FullHd1080),
            ..Default::default()
        }))
        .expect("1080")
        .total,
        2
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            hdr_format: Some(HdrFormat::Hdr10),
            ..Default::default()
        }))
        .expect("hdr")
        .total,
        2
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            keyword: Some("ALPH".to_string()),
            ..Default::default()
        }))
        .expect("keyword")
        .total,
        1
    );

    let title_asc = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::Title,
            direction: SortDirection::Asc,
            limit: 10,
            ..Default::default()
        })
        .expect("title sort");
    assert_eq!(
        title_asc
            .items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Alpha", "Beta", "Delta Show", "Gamma"]
    );
    let year_desc = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::Year,
            direction: SortDirection::Desc,
            limit: 10,
            ..Default::default()
        })
        .expect("year sort");
    assert_eq!(
        year_desc
            .items
            .iter()
            .map(|item| item.year)
            .collect::<Vec<_>>(),
        vec![Some(2022), Some(2015), Some(2010), Some(2001)]
    );
    let rating_desc = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::Rating,
            direction: SortDirection::Desc,
            limit: 10,
            ..Default::default()
        })
        .expect("rating sort");
    assert_eq!(rating_desc.items[0].title, "Gamma");
    let last_played = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::LastPlayed,
            direction: SortDirection::Desc,
            limit: 10,
            ..Default::default()
        })
        .expect("last played sort");
    assert_eq!(last_played.items[0].id, beta.id);

    let page = db
        .get_library_page(&LibraryQuery {
            limit: 2,
            offset: 1,
            ..Default::default()
        })
        .expect("page");
    assert_eq!(page.total, 4);
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Gamma", "Beta"]
    );

    let facets = db.get_library_facets().expect("facets");
    let find = |list: &[FacetCount], value: &str| {
        list.iter()
            .find(|item| item.value == value)
            .map(|item| item.count)
    };
    assert_eq!(find(&facets.types, "movie"), Some(3));
    assert_eq!(find(&facets.types, "show"), Some(1));
    assert_eq!(find(&facets.watched, "watched"), Some(1));
    assert_eq!(find(&facets.watched, "unwatched"), Some(3));
    assert_eq!(find(&facets.genres, "Drama"), Some(3));
    assert_eq!(find(&facets.genres, "Horror"), Some(1));
    assert_eq!(find(&facets.years, "2010"), Some(1));
    assert_eq!(find(&facets.resolutions, "4k"), Some(1));
    assert_eq!(find(&facets.resolutions, "1080p"), Some(2));
    assert_eq!(find(&facets.hdr_formats, "hdr10"), Some(2));
    let source_a_facet = facets
        .sources
        .iter()
        .find(|item| item.source_id == source_a.id)
        .expect("source facet a");
    assert_eq!(source_a_facet.count, 2);
    let source_b_facet = facets
        .sources
        .iter()
        .find(|item| item.source_id == source_b.id)
        .expect("source facet b");
    assert_eq!(source_b_facet.count, 2);
}

#[test]
fn search_ignores_case_width_punctuation_and_finds_people_and_two_han_chars() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "search-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("night.mkv", file_meta(100)),
            scanned("star.mkv", file_meta(100)),
        ],
    );
    let mut movie = movie_scrape("Night Signal", Some(6101));
    movie.original_title = Some("夜航星图".to_string());
    movie.people = vec![CreditInput {
        name: "Mina Hart".to_string(),
        tmdb_id: Some(6102),
        role: "cast".to_string(),
        department: None,
        character: Some("Lead".to_string()),
        order: 1,
    }];
    let movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &movie)
        .expect("movie");
    let mut show_data = show_scrape("Star Harbor", Some(6201));
    show_data.original_title = Some("星港纪事".to_string());
    show_data.people = vec![CreditInput {
        name: "Mina Hart".to_string(),
        tmdb_id: Some(6102),
        role: "cast".to_string(),
        department: None,
        character: Some("Captain".to_string()),
        order: 1,
    }];
    let show = db.test_write_show_scrape(&show_data).expect("show");
    add_episode(db, show.id, 1, 1, "Pilot", &[batch.new_file_ids[1]]);

    let hyphen = db.find("night-signal", 10).expect("hyphen search");
    assert!(hyphen
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == movie.id));
    let full_width = db
        .find("ＮＩＧＨＴ　ＳＩＧＮＡＬ", 10)
        .expect("width search");
    assert!(full_width
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == movie.id));
    let two_han = db.find("夜航", 10).expect("two han search");
    assert!(two_han
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == movie.id));
    let other_han = db.find("星港", 10).expect("show original search");
    assert!(other_han
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == show.id));
    let person = db.find("MINA-HART", 10).expect("person search");
    assert!(person
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie
            && hit.id == movie.id
            && hit.matched_person.as_deref() == Some("Mina Hart")));
    assert!(person
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == show.id));
    assert!(person.people.iter().any(|p| p.name == "Mina Hart"));
    let limited = db.find("star", 1).expect("limited");
    assert!(limited.media.len() <= 1);
    let none = db.find("---", 10).expect("punctuation only");
    assert!(none.media.is_empty());
}

#[test]
fn home_and_library_reads_do_not_wait_for_bulk_scan_writes() {
    let _serial = serial_test_guard();
    let path = unique_db_path();
    remove_db_files(&path);
    let db = Arc::new(VeloxDatabase::open(&path).expect("open"));
    let source = db
        .create_source(&source_input("wal-source", SourceKind::Smb))
        .expect("source");
    let source_id = source.id;
    let (tx, rx) = mpsc::channel();
    let writer = Arc::clone(&db);
    let (read_tx, read_rx) = std::sync::mpsc::channel::<()>();
    let handle = std::thread::spawn(move || {
        let mut conn = writer.write_conn().expect("writer conn");
        let tx_write = conn.transaction().expect("writer tx");
        {
            let mut stmt = tx_write
                .prepare(
                    "INSERT INTO files (source_id, locator, size_bytes, hdr_format, first_seen_at_epoch_sec)
                     VALUES (?1, ?2, ?3, 'sdr', ?4)",
                )
                .expect("prepare insert");
            for index in 0..8_000 {
                stmt.execute(params![
                    source_id as i64,
                    format!("bulk-{index}.mkv"),
                    1024_i64,
                    1_700_000_000_i64,
                ])
                .expect("bulk insert");
            }
        }
        tx.send(()).expect("signal started");
        // Commits only after the reads are done, or after giving up on them.
        let _ = read_rx.recv_timeout(Duration::from_secs(30));
        tx_write.commit().expect("commit bulk");
    });

    rx.recv().expect("writer started");
    let start = Instant::now();
    let recent = db.get_recently_added(10).expect("recent");
    let continuing = db.get_continue_watching(10).expect("continue");
    let long = db
        .get_long_unwatched_at(30, 1_800_000_000, 10)
        .expect("long");
    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("library");
    let elapsed = start.elapsed();
    assert!(
        !handle.is_finished(),
        "home/library reads waited for writer"
    );
    let _ = read_tx.send(());
    assert!(recent.is_empty());
    assert!(continuing.is_empty());
    assert!(long.is_empty());
    assert_eq!(page.total, 0);
    assert!(
        elapsed < Duration::from_secs(20),
        "home/library reads waited for writer: {elapsed:?}"
    );
    handle.join().expect("writer thread");
    let file_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .expect("count");
    assert_eq!(file_count, 8_000);
    drop(db);
    remove_db_files(&path);
}

#[test]
fn explain_query_plans_use_indexes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let recent_plan = explain_plan(
        db,
        crate::home::RECENT_IDS_SQL,
        &[rusqlite::types::Value::Integer(20)],
    );
    let long_plan = explain_plan(
        db,
        &crate::home::long_unwatched_ids_sql(),
        &[
            rusqlite::types::Value::Integer(1_700_000_000),
            rusqlite::types::Value::Integer(20),
        ],
    );
    let continue_movie_plan = explain_plan(
        db,
        &crate::home::continue_movies_sql(),
        &[rusqlite::types::Value::Integer(20)],
    );
    let continue_episode_plan = explain_plan(
        db,
        &crate::home::show_episodes_sql(),
        &[rusqlite::types::Value::Integer(1)],
    );
    let (library_sql, library_params) =
        crate::library::build_library_page_query(&LibraryQuery::default());
    let library_plan = explain_plan(db, &library_sql, &library_params);
    let (library_count_sql, library_count_params) =
        crate::library::build_library_count_query(&LibraryFilter::default());
    let library_count_plan = explain_plan(db, &library_count_sql, &library_count_params);
    let (filtered_sql, filtered_params) = crate::library::build_library_page_query(&LibraryQuery {
        filter: LibraryFilter {
            source_id: Some(1),
            watched: Some(false),
            genre: Some("Drama".to_string()),
            year_min: Some(2000),
            year_max: Some(2025),
            resolution: Some(ResolutionBucket::FullHd1080),
            hdr_format: Some(HdrFormat::Hdr10),
            ..Default::default()
        },
        sort: LibrarySort::Rating,
        direction: SortDirection::Desc,
        limit: 20,
        offset: 0,
        poster_badges: false,
    });
    let filtered_plan = explain_plan(db, &filtered_sql, &filtered_params);
    let show_state_sql = format!(
        "WITH {} SELECT s.id, s.year, COALESCE(sp.watched, 0) FROM shows s LEFT JOIN show_state sp ON sp.show_id = s.id",
        crate::visibility::show_state_cte(None)
    );
    let show_state_plan = explain_plan(db, &show_state_sql, &[]);
    assert!(show_state_plan
        .iter()
        .any(|line| line.contains("MATERIALIZE show_state")));
    for line in &show_state_plan {
        if line.starts_with("SCAN ") {
            assert!(
                !line.contains("ef") && !line.contains("episode_files"),
                "show_state nested scan: {line}"
            );
        }
    }
    let single_show_sql = format!(
        "WITH {} SELECT watched FROM show_state WHERE show_id = 1",
        crate::visibility::show_state_cte(Some(1))
    );
    let single_show_plan = explain_plan(db, &single_show_sql, &[]);
    assert!(single_show_plan
        .iter()
        .any(|line| line.contains("idx_episode_files_show")));

    // The state of the shows on a page: each play state is found by its file,
    // not by reading those shows' files again for every play state.
    let page_shows_sql = format!(
        "WITH {} SELECT show_id FROM show_state",
        crate::visibility::show_state_cte_for_ids(&[1, 2, 3])
    );
    let page_shows_plan = explain_plan(db, &page_shows_sql, &[]);
    assert!(
        page_shows_plan
            .iter()
            .any(|line| line.starts_with("SEARCH ps USING INTEGER PRIMARY KEY")),
        "{page_shows_plan:?}"
    );

    println!("recent: {recent_plan:?}");
    println!("long: {long_plan:?}");
    println!("continue_movies: {continue_movie_plan:?}");
    println!("continue_episodes: {continue_episode_plan:?}");
    println!("library: {library_plan:?}");
    println!("library_count: {library_count_plan:?}");
    println!("filtered: {filtered_plan:?}");

    for (name, plan) in [
        ("recent", &recent_plan),
        ("long", &long_plan),
        ("continue_movies", &continue_movie_plan),
        ("continue_episodes", &continue_episode_plan),
        ("library", &library_plan),
        ("library_count", &library_count_plan),
        ("filtered", &filtered_plan),
    ] {
        let uses_index = plan
            .iter()
            .any(|line| line.contains("USING INDEX") || line.contains("USING COVERING INDEX"));
        assert!(uses_index, "{name} plan does not use an index: {plan:?}");
    }
    assert!(recent_plan
        .iter()
        .any(|line| line.contains("idx_movies_added")));
    assert!(recent_plan
        .iter()
        .any(|line| line.contains("idx_shows_latest_episode_added")));
    assert!(long_plan
        .iter()
        .any(|line| line.contains("idx_movies_added")));
    assert!(long_plan
        .iter()
        .any(|line| line.contains("idx_shows_added")));
    assert!(continue_movie_plan
        .iter()
        .any(|line| line.contains("idx_movie_files_movie")));
    assert!(continue_movie_plan
        .iter()
        .any(|line| line.contains("USING INTEGER PRIMARY KEY")));
    assert!(continue_episode_plan
        .iter()
        .any(|line| line.contains("idx_episodes_show")));
    assert!(continue_episode_plan
        .iter()
        .any(|line| line.contains("episode_files")));
    assert!(continue_episode_plan
        .iter()
        .any(|line| line.contains("idx_play_states_last_played")
            || line.contains("USING INTEGER PRIMARY KEY")));
    assert!(filtered_plan
        .iter()
        .any(|line| line.contains("idx_movies_year")));
    assert!(filtered_plan
        .iter()
        .any(|line| line.contains("idx_shows_year")));
}
#[test]
fn scale_home_library_and_search_under_50ms_in_debug() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let now = 1_800_000_000_i64;
    let day = 86_400_i64;
    {
        let mut conn = db.write_conn().expect("write conn");
        let tx = conn.transaction().expect("tx");
        let source1: i64 = {
            tx.execute(
                "INSERT INTO sources (kind, name, address, options, sort_order, available, created_at_epoch_sec)
                 VALUES ('local', 'scale-a', '/scale/a', '', 0, 1, ?1)",
                params![now],
            )
            .expect("source a");
            tx.last_insert_rowid()
        };
        let source2: i64 = {
            tx.execute(
                "INSERT INTO sources (kind, name, address, options, sort_order, available, created_at_epoch_sec)
                 VALUES ('local', 'scale-b', '/scale/b', '', 1, 1, ?1)",
                params![now],
            )
            .expect("source b");
            tx.last_insert_rowid()
        };

        let genre_pool = ["Drama", "Comedy", "Horror", "Action", "Science Fiction"];
        let mut file_stmt = tx
            .prepare(
                "INSERT INTO files (
                    source_id, locator, folder, size_bytes, modified_at_epoch_sec, etag,
                    duration_ms, width, height, video_codec, hdr_format,
                    audio_codec, audio_channels, first_seen_at_epoch_sec,
                    seen_in_scan, probed, in_library
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'hevc', ?10, 'eac3', 6, ?11, 1, 1, 1)",
            )
            .expect("file stmt");
        let mut movie_stmt = tx
            .prepare(
                "INSERT INTO movies (
                    title, original_title, sort_title, year, overview, runtime_ms,
                    rating, tmdb_id, imdb_id, match_status, added_at_epoch_sec,
                    title_search, original_search, sort_key, title_pinyin,
                    title_initials, original_pinyin, original_initials
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 600000, ?6, ?7, NULL, 'auto', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )
            .expect("movie stmt");
        let mut movie_genre_stmt = tx
            .prepare("INSERT OR IGNORE INTO movie_genres (movie_id, genre) VALUES (?1, ?2)")
            .expect("movie genre stmt");
        let mut movie_file_stmt = tx
            .prepare(
                "INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec)
                 VALUES (?1, ?2, ?3)",
            )
            .expect("movie file stmt");
        let mut show_stmt = tx
            .prepare(
                "INSERT INTO shows (
                    title, original_title, sort_title, year, overview, rating,
                    tmdb_id, imdb_id, match_status, added_at_epoch_sec,
                    latest_episode_added_at_epoch_sec,
                    title_search, original_search, sort_key, title_pinyin,
                    title_initials, original_pinyin, original_initials
                 ) VALUES (?1, NULL, ?1, ?2, 'Series', ?3, ?4, NULL, 'auto', ?5, ?5, ?6, '', ?7, ?8, ?9, '', '')",
            )
            .expect("show stmt");
        let mut show_genre_stmt = tx
            .prepare("INSERT INTO show_genres (show_id, genre) VALUES (?1, ?2)")
            .expect("show genre stmt");
        let mut season_stmt = tx
            .prepare(
                "INSERT INTO seasons (show_id, season_number, title, overview)
                 VALUES (?1, ?2, ?3, NULL)",
            )
            .expect("season stmt");
        let mut episode_stmt = tx
            .prepare(
                "INSERT INTO episodes (
                    show_id, season_id, season_number, episode_number,
                    title, original_title, overview, runtime_ms, rating,
                    tmdb_id, match_status, added_at_epoch_sec,
                    first_file_added_at_epoch_sec
                 ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, 2400000, 7.5, ?6, 'auto', ?7, ?7)",
            )
            .expect("episode stmt");
        let mut episode_file_stmt = tx
            .prepare("INSERT INTO episode_files (file_id, episode_id) VALUES (?1, ?2)")
            .expect("episode file stmt");
        let mut progress_stmt = tx
            .prepare(
                "INSERT INTO play_states (
                    file_id, position_ms, duration_ms, watched,
                    last_played_at_epoch_sec, updated_at_epoch_sec
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            )
            .expect("progress stmt");
        let mut person_stmt = tx
            .prepare(
                "INSERT INTO people (name, name_search, tmdb_id, imdb_id)
                 VALUES (?1, ?2, ?3, NULL)",
            )
            .expect("person stmt");
        let mut credit_stmt = tx
            .prepare(
                "INSERT INTO credits (
                    media_type, media_id, person_id, role, department,
                    character_name, ordering
                 ) VALUES ('movie', ?1, ?2, 'cast', '', ?3, ?4)",
            )
            .expect("credit stmt");

        let mut person_ids = Vec::with_capacity(1_000);
        for p in 0..1_000_i64 {
            let name = format!("Performer {p:04}");
            person_stmt
                .execute(params![name, normalize_search(&name), 5_000_000 + p])
                .expect("person");
            person_ids.push(tx.last_insert_rowid());
        }

        let mut movie_file_ids = Vec::with_capacity(8_000);
        for i in 0..8_000_i64 {
            let title = if i == 420 {
                "Kestrel Odyssey 0420".to_string()
            } else if i == 421 {
                "落潮星球".to_string()
            } else {
                format!("Fictional Film {i:05}")
            };
            let original = if i % 10 == 0 {
                Some(format!("Original Film {i:05}"))
            } else {
                None
            };
            let year = 1980 + (i % 45);
            let rating = 5.0 + ((i % 50) as f64) / 10.0;
            let added = if (3_500..3_700).contains(&i) {
                now - 100 * day + i
            } else {
                now - 1_000 + i
            };
            let title_fields = crate::sort::sort_fields(&title);
            let original_fields = crate::sort::sort_fields(original.as_deref().unwrap_or(""));
            let sort_fields = crate::sort::sort_fields(&title);
            movie_stmt
                .execute(params![
                    title,
                    original,
                    title,
                    year,
                    "Film overview",
                    rating,
                    1_000_000 + i,
                    added,
                    title_search_text(&title),
                    original
                        .as_deref()
                        .map(title_search_text)
                        .unwrap_or_default(),
                    sort_fields.sort_key,
                    title_fields.pinyin_full,
                    title_fields.pinyin_initials,
                    original_fields.pinyin_full,
                    original_fields.pinyin_initials,
                ])
                .expect("insert movie");
            let movie_id = tx.last_insert_rowid();
            movie_genre_stmt
                .execute(params![movie_id, genre_pool[(i % 5) as usize]])
                .expect("movie genre");
            let source = if i % 2 == 0 { source1 } else { source2 };
            let (width, height, hdr) = match i % 3 {
                0 => (1280_i64, 720_i64, "sdr"),
                1 => (1920_i64, 1080_i64, "hdr10"),
                _ => (3840_i64, 1600_i64, "hlg"),
            };
            file_stmt
                .execute(params![
                    source,
                    format!("movie/{i}.mkv"),
                    "movie".to_string(),
                    1_000_000_000_i64,
                    1_700_000_000_i64,
                    format!("etag-{i}"),
                    600_000_i64,
                    width,
                    height,
                    hdr,
                    added,
                ])
                .expect("movie file");
            let file_id = tx.last_insert_rowid();
            movie_file_ids.push(file_id);
            movie_file_stmt
                .execute(params![file_id, movie_id, added])
                .expect("movie file link");
            let start_person = ((i * 5) % 1_000) as usize;
            for k in 0..5_usize {
                let person_id = person_ids[(start_person + k) % 1_000];
                credit_stmt
                    .execute(params![movie_id, person_id, format!("Role {k}"), k as i64])
                    .expect("credit");
            }
            if i < 2_000 {
                let (position, watched) = if i < 1_000 {
                    (120_000_i64, 0_i64)
                } else {
                    (600_000_i64, 1_i64)
                };
                let last = if i < 1_000 {
                    now - 50_000 + i
                } else {
                    now - 40_000 + i
                };
                progress_stmt
                    .execute(params![file_id, position, 600_000_i64, watched, last])
                    .expect("movie progress");
            }
        }
        // A 4000-file folder in source1 for folder browsing.
        let mut folder_file_ids = Vec::with_capacity(4_000);
        for k in 0..4_000_i64 {
            file_stmt
                .execute(params![
                    source1,
                    format!("folder/file_{k:04}.mkv"),
                    "folder".to_string(),
                    500_000_000_i64,
                    1_700_000_000_i64,
                    format!("folder-etag-{k}"),
                    600_000_i64,
                    1920_i64,
                    1080_i64,
                    "sdr",
                    now,
                ])
                .expect("folder file");
            folder_file_ids.push(tx.last_insert_rowid());
        }

        let mut flat_episode_file_ids: Vec<i64> = Vec::with_capacity(8_000);
        let mut show_ids: Vec<i64> = Vec::with_capacity(300);
        let mut episode_ids: Vec<i64> = Vec::with_capacity(8_000);
        for s in 0..300_i64 {
            let title = format!("Fictional Series {s:03}");
            let added = now - 500 + s;
            let show_fields = crate::sort::sort_fields(&title);
            show_stmt
                .execute(params![
                    title,
                    2000 + (s % 20),
                    6.5 + ((s % 20) as f64) / 10.0,
                    2_000_000 + s,
                    added,
                    title_search_text(&title),
                    show_fields.sort_key,
                    show_fields.pinyin_full,
                    show_fields.pinyin_initials,
                ])
                .expect("show");
            let show_id = tx.last_insert_rowid();
            show_ids.push(show_id);
            show_genre_stmt
                .execute(params![show_id, genre_pool[(s % 5) as usize]])
                .expect("show genre");
            let count = if s == 299 {
                1_000
            } else if s < 123 {
                24
            } else {
                23
            };
            let season_count = ((count + 23) / 24).max(3);
            let mut season_ids = Vec::with_capacity(season_count as usize);
            for season_number in 1..=season_count {
                season_stmt
                    .execute(params![
                        show_id,
                        season_number,
                        format!("Season {season_number}")
                    ])
                    .expect("season");
                season_ids.push(tx.last_insert_rowid());
            }
            for j in 0..count {
                let season_index = (j / 24) as usize;
                let season_number = season_index as i64 + 1;
                let episode_number = j % 24 + 1;
                episode_stmt
                    .execute(params![
                        show_id,
                        season_ids[season_index],
                        season_number,
                        episode_number,
                        format!("Episode {}", j + 1),
                        3_000_000 + s * 2_000 + j,
                        added,
                    ])
                    .expect("episode");
                let episode_id = tx.last_insert_rowid();
                episode_ids.push(episode_id);
                let source = if (s + j) % 2 == 0 { source1 } else { source2 };
                let height = if (s + j) % 3 == 0 { 1080_i64 } else { 720_i64 };
                file_stmt
                    .execute(params![
                        source,
                        format!("show/{s}/ep{j}.mkv"),
                        format!("show/{s}"),
                        500_000_000_i64,
                        1_700_000_000_i64,
                        format!("ep-etag-{s}-{j}"),
                        2_400_000_i64,
                        height * 16 / 9,
                        height,
                        if (s + j) % 2 == 0 { "sdr" } else { "hdr10" },
                        added,
                    ])
                    .expect("episode file");
                let file_id = tx.last_insert_rowid();
                flat_episode_file_ids.push(file_id);
                episode_file_stmt
                    .execute(params![file_id, episode_id])
                    .expect("episode file link");
            }
        }
        assert_eq!(flat_episode_file_ids.len(), 8_000);
        for s in 0..100_usize {
            for j in 0..10_usize {
                let file_id = flat_episode_file_ids[s * 1000 / 100 + j];
                let watched = if j % 2 == 0 { 0_i64 } else { 1_i64 };
                let position = if j % 2 == 0 {
                    120_000_i64
                } else {
                    2_400_000_i64
                };
                progress_stmt
                    .execute(params![
                        file_id,
                        position,
                        2_400_000_i64,
                        watched,
                        now - 30_000 + (s * 10 + j) as i64,
                    ])
                    .expect("episode progress");
            }
        }
        {
            let mut image_stmt = tx
                .prepare(
                    "INSERT INTO images (
                        owner_type, owner_id, kind, remote_url, local_path, width, height,
                        size_bytes, last_used_at_epoch_sec, user_generated, created_at_epoch_sec
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?9)",
                )
                .expect("image stmt");
            for movie_id in 1..=8_000_i64 {
                image_stmt
                    .execute(params![
                        "movie",
                        movie_id,
                        "poster",
                        format!("https://example.invalid/poster-{movie_id}.jpg"),
                        format!("cache/poster-{movie_id}.jpg"),
                        300_i64,
                        450_i64,
                        10_000_i64,
                        now,
                    ])
                    .expect("movie poster");
            }
            for show_id in &show_ids {
                image_stmt
                    .execute(params![
                        "show",
                        show_id,
                        "poster",
                        format!("https://example.invalid/show-poster-{show_id}.jpg"),
                        format!("cache/show-poster-{show_id}.jpg"),
                        300_i64,
                        450_i64,
                        8_000_i64,
                        now,
                    ])
                    .expect("show poster");
                image_stmt
                    .execute(params![
                        "show",
                        show_id,
                        "backdrop",
                        format!("https://example.invalid/show-backdrop-{show_id}.jpg"),
                        format!("cache/show-backdrop-{show_id}.jpg"),
                        1280_i64,
                        720_i64,
                        30_000_i64,
                        now,
                    ])
                    .expect("show backdrop");
            }
            for episode_id in &episode_ids {
                image_stmt
                    .execute(params![
                        "episode",
                        episode_id,
                        "still",
                        format!("https://example.invalid/still-{episode_id}.jpg"),
                        format!("cache/still-{episode_id}.jpg"),
                        1280_i64,
                        720_i64,
                        20_000_i64,
                        now,
                    ])
                    .expect("episode still");
            }
            for file_id in movie_file_ids.iter().take(2_000) {
                image_stmt
                    .execute(params![
                        "file",
                        file_id,
                        "pause_frame",
                        Option::<String>::None,
                        format!("cache/pause-{file_id}.jpg"),
                        640_i64,
                        360_i64,
                        12_000_i64,
                        now,
                    ])
                    .expect("movie pause");
            }
            for file_id in flat_episode_file_ids.iter().take(1_000) {
                image_stmt
                    .execute(params![
                        "file",
                        file_id,
                        "pause_frame",
                        Option::<String>::None,
                        format!("cache/pause-ep-{file_id}.jpg"),
                        640_i64,
                        360_i64,
                        12_000_i64,
                        now,
                    ])
                    .expect("episode pause");
            }
            let mut track_stmt = tx
                .prepare(
                    "INSERT INTO file_tracks (
                        file_id, kind, ordering, stream_index, language, title, codec, profile,
                        channels, is_default, is_forced, is_external, external_path
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 0, NULL)",
                )
                .expect("track stmt");
            let all_files: Vec<i64> = movie_file_ids
                .iter()
                .chain(folder_file_ids.iter())
                .chain(flat_episode_file_ids.iter())
                .copied()
                .collect();
            for (index, file_id) in all_files.iter().enumerate() {
                track_stmt
                    .execute(params![
                        *file_id,
                        "video",
                        0_i64,
                        0_i64,
                        Option::<String>::None,
                        Option::<String>::None,
                        "hevc",
                        "Main 10",
                        Option::<i64>::None,
                        1_i64,
                    ])
                    .expect("video track");
                track_stmt
                    .execute(params![
                        *file_id,
                        "audio",
                        1_i64,
                        1_i64,
                        "eng",
                        "Main Audio",
                        "eac3",
                        "Atmos",
                        6_i64,
                        1_i64,
                    ])
                    .expect("audio track");
                if index % 5 == 0 {
                    track_stmt
                        .execute(params![
                            *file_id,
                            "subtitle",
                            2_i64,
                            2_i64,
                            "eng",
                            "English",
                            "srt",
                            Option::<String>::None,
                            Option::<i64>::None,
                            0_i64,
                        ])
                        .expect("subtitle track");
                }
            }
        }
        drop((
            file_stmt,
            movie_stmt,
            movie_genre_stmt,
            movie_file_stmt,
            show_stmt,
            show_genre_stmt,
            season_stmt,
            episode_stmt,
            episode_file_stmt,
            progress_stmt,
            person_stmt,
            credit_stmt,
        ));
        tx.commit().expect("commit fixture");
    }

    let count = |sql: &str| -> i64 {
        db.read_conn()
            .expect("read")
            .query_row(sql, [], |row| row.get(0))
            .expect("count")
    };
    assert_eq!(count("SELECT COUNT(*) FROM files"), 20_000);
    assert_eq!(count("SELECT COUNT(*) FROM movies"), 8_000);
    assert_eq!(count("SELECT COUNT(*) FROM shows"), 300);
    assert_eq!(count("SELECT COUNT(*) FROM episodes"), 8_000);
    assert_eq!(count("SELECT COUNT(*) FROM play_states"), 3_000);
    let show_detail_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM episodes WHERE show_id = 300",
            [],
            |row| row.get(0),
        )
        .expect("long show episodes");
    assert_eq!(show_detail_count, 1_000);

    let limit_multiplier = if std::env::var_os("CI").is_some() {
        5.0
    } else {
        1.0
    };
    let mut timings: Vec<(String, f64, f64)> = Vec::new();
    let mut timed = |name: &str, limit: f64, f: &mut dyn FnMut()| {
        // The queries run on this thread; CPU time ignores a busy machine.
        let start = velox_test_support::thread_cpu_time();
        f();
        let ms = (velox_test_support::thread_cpu_time() - start).as_secs_f64() * 1_000.0;
        timings.push((name.to_string(), ms, limit * limit_multiplier));
    };

    let mut continue_items = 0usize;
    timed("continue_watching", 50.0, &mut || {
        continue_items = db.get_continue_watching(20).expect("continue").len();
    });
    let mut recent_items = 0usize;
    timed("recently_added", 50.0, &mut || {
        recent_items = db.get_recently_added(20).expect("recent").len();
    });
    let mut long_items = 0usize;
    timed("long_unwatched", 50.0, &mut || {
        long_items = db
            .get_long_unwatched_at(30, now, 20)
            .expect("long unwatched")
            .len();
    });
    timed("library_first_page", 50.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery::default())
            .expect("library page");
        assert_eq!(page.total, 8_300);
        assert_eq!(page.items.len(), 50);
    });

    for (mode_name, media_type) in [
        ("mixed", None),
        ("movies", Some(MediaType::Movie)),
        ("shows", Some(MediaType::Show)),
    ] {
        for (sort_name, sort) in [
            ("added", LibrarySort::AddedAt),
            ("title", LibrarySort::Title),
            ("year", LibrarySort::Year),
            ("rating", LibrarySort::Rating),
            ("last_played", LibrarySort::LastPlayed),
        ] {
            let mut query = LibraryQuery {
                filter: LibraryFilter {
                    media_type,
                    ..Default::default()
                },
                sort,
                direction: SortDirection::Desc,
                limit: 50,
                offset: 0,
                poster_badges: false,
            };
            timed(&format!("page_{mode_name}_{sort_name}"), 50.0, &mut || {
                let page = db.get_library_page(&query).expect("sorted page");
                assert_eq!(page.items.len(), 50);
            });
            if sort == LibrarySort::LastPlayed && media_type.is_none() {
                query.filter.watched = Some(false);
                timed("page_mixed_unwatched_last_played", 50.0, &mut || {
                    let page = db.get_library_page(&query).expect("unwatched page");
                    assert_eq!(page.items.len(), 50);
                });
                query.filter.watched = Some(true);
                timed("page_mixed_watched_last_played", 50.0, &mut || {
                    let page = db.get_library_page(&query).expect("watched page");
                    assert_eq!(page.items.len(), 50);
                });
            }
        }
    }

    let mut title_hits = 0usize;
    timed("search_title", 50.0, &mut || {
        let results = db.find("kestrel odyssey 0420", 20).expect("title search");
        title_hits = results.media.len();
        assert!(results.media.iter().any(|hit| hit.id == 421));
    });
    let mut actor_hits = 0usize;
    timed("search_actor", 50.0, &mut || {
        let results = db.find("Performer 0777", 20).expect("actor search");
        actor_hits = results.media.len();
        assert!(!results.media.is_empty());
        assert!(results
            .media
            .iter()
            .any(|hit| hit.matched_person.as_deref() == Some("Performer 0777")));
    });
    timed("search_pinyin", 50.0, &mut || {
        let results = db.find("luochao", 20).expect("pinyin search");
        assert!(results.media.iter().any(|hit| hit.title == "落潮星球"));
        let initials = db.find("lcxq", 20).expect("pinyin initials");
        assert!(initials.media.iter().any(|hit| hit.title == "落潮星球"));
    });
    timed("library_keyword", 50.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery {
                filter: LibraryFilter {
                    keyword: Some("kestrel odyssey 0420".to_string()),
                    ..Default::default()
                },
                limit: 20,
                ..Default::default()
            })
            .expect("keyword library");
        assert_eq!(page.total, 1);
    });
    let mut facet_count = 0usize;
    timed("filters_facets", 100.0, &mut || {
        let facets = db.get_library_facets().expect("facets");
        facet_count = facets.genres.len() + facets.resolutions.len();
    });
    timed("folder_4000_files", 100.0, &mut || {
        let files = db
            .list_folder(source_id_by_name(db, "scale-a"), "folder")
            .expect("folder");
        assert_eq!(files.len(), 4_000);
    });
    let mut long_show_episodes = 0usize;
    timed("show_detail_1000_episodes", 100.0, &mut || {
        let long_show_id: u64 = db
            .read_conn()
            .expect("read")
            .query_row(
                "SELECT id FROM shows WHERE title = 'Fictional Series 299'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .expect("long show id") as u64;
        let show = db
            .get_show_detail(long_show_id)
            .expect("show detail")
            .expect("show");
        long_show_episodes = show
            .seasons
            .iter()
            .map(|season| season.episodes.len())
            .sum();
    });
    assert_eq!(long_show_episodes, 1_000);

    // Extreme case: every file has a play state.
    {
        let mut conn = db.write_conn().expect("write");
        let tx = conn.transaction().expect("tx");
        tx.execute(
            "INSERT OR IGNORE INTO play_states (
                file_id, position_ms, duration_ms, watched,
                last_played_at_epoch_sec, updated_at_epoch_sec
             )
             SELECT id, 120000, 600000, 0, ?1 - id, ?1 - id FROM files",
            params![now],
        )
        .expect("play all files");
        tx.commit().expect("commit all played");
    }
    let all_played = count("SELECT COUNT(*) FROM play_states");
    assert_eq!(all_played, 20_000);
    timed("page_all_played_default", 150.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery {
                limit: 50,
                ..Default::default()
            })
            .expect("all played default");
        assert_eq!(page.items.len(), 50);
    });
    timed("page_all_played_last_played", 150.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery {
                sort: LibrarySort::LastPlayed,
                direction: SortDirection::Desc,
                limit: 50,
                ..Default::default()
            })
            .expect("all played lastplayed");
        assert_eq!(page.items.len(), 50);
    });
    timed("page_all_played_unwatched", 150.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery {
                filter: LibraryFilter {
                    watched: Some(false),
                    ..Default::default()
                },
                sort: LibrarySort::LastPlayed,
                direction: SortDirection::Desc,
                limit: 50,
                ..Default::default()
            })
            .expect("all played unwatched");
        assert_eq!(page.items.len(), 50);
    });

    println!(
        "scale fixture: continue={continue_items} recent={recent_items} long={long_items} title_hits={title_hits} actor_hits={actor_hits} facets={facet_count} long_show_eps={long_show_episodes}"
    );
    for (name, ms, limit) in &timings {
        println!("scale timing {name}: {ms:.2} ms (limit {limit:.0} ms)");
    }
    assert!(continue_items > 0);
    assert_eq!(recent_items, 20);
    assert_eq!(long_items, 20);
    assert!(title_hits > 0 && actor_hits > 0);
    for (name, ms, limit) in &timings {
        assert!(
            *ms < *limit,
            "{name} used {ms:.2} ms of CPU, expected under {limit:.0} ms"
        );
    }
}
