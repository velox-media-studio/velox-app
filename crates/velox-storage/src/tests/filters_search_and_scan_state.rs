use super::*;
use rusqlite::params;
use velox_model::library::{
    resolution_bucket, FileMatchState, FileTarget, MatchOrigin, MediaRef, ResolutionBucket,
    SortDirection,
};

fn episode_id_by_number(db: &VeloxDatabase, show_id: u64, season: u32, number: u32) -> u64 {
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT id FROM episodes
             WHERE show_id = ?1 AND season_number = ?2 AND episode_number = ?3",
            params![show_id as i64, season as i64, number as i64],
            |row| row.get::<_, i64>(0),
        )
        .expect("episode id") as u64
}

fn image(kind: ImageKind, remote: Option<&str>, local: Option<&str>, size: u64) -> ImageInput {
    ImageInput {
        kind,
        remote_url: remote.map(str::to_string),
        local_path: local.map(str::to_string),
        width: Some(300),
        height: Some(450),
        size_bytes: size,
        last_used_at_epoch_sec: Some(10),
    }
}

#[test]
fn facets_match_every_filter_and_resolution_rule() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "facet-a");
    let source_b = create_source(db, "facet-b");
    let batch = scan_files(
        db,
        source_a.id,
        &[
            scanned(
                "wide4k.mkv",
                file_meta_video(100, 3840, 1600, HdrFormat::Hdr10),
            ),
            scanned("qhd.mkv", file_meta_video(100, 2560, 1080, HdrFormat::Sdr)),
            scanned("fhd.mkv", file_meta_video(100, 1920, 800, HdrFormat::Hlg)),
            scanned(
                "hd.mkv",
                file_meta_video(100, 1280, 600, HdrFormat::DolbyVision),
            ),
            scanned("sd.mkv", file_meta_video(100, 640, 480, HdrFormat::Sdr)),
            scanned("missing.mkv", file_meta(100)),
        ],
    );
    for (index, probe) in [
        probe_meta(3840, 1600, HdrFormat::Hdr10),
        probe_meta(2560, 1080, HdrFormat::Sdr),
        probe_meta(1920, 800, HdrFormat::Hlg),
        probe_meta(1280, 600, HdrFormat::DolbyVision),
        probe_meta(640, 480, HdrFormat::Sdr),
    ]
    .iter()
    .enumerate()
    {
        db.write_file_probe(batch.new_file_ids[index], probe)
            .expect("probe bucket file");
    }
    db.write_file_probe(
        batch.new_file_ids[5],
        &FileProbe {
            duration_ms: Some(1000),
            width: None,
            height: Some(1080),
            video_codec: None,
            hdr_format: Some(HdrFormat::Sdr),
            audio_codec: None,
            audio_channels: None,
            bit_rate_bps: None,
            has_atmos: false,
            tracks: Vec::new(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe missing width");

    let mut scrape = movie_scrape("Wide Four K", Some(7001));
    scrape.year = Some(2020);
    scrape.genres = vec!["Drama".to_string()];
    let wide = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("wide");
    scrape.title = "QHD Film".to_string();
    scrape.tmdb_id = Some(7002);
    scrape.year = Some(2021);
    scrape.genres = vec!["drama".to_string()];
    let qhd = db
        .test_write_movie_scrape(&[batch.new_file_ids[1]], &scrape)
        .expect("qhd");
    scrape.title = "Missing Width".to_string();
    scrape.tmdb_id = Some(7003);
    scrape.year = Some(2022);
    scrape.genres = vec!["DRAMA".to_string()];
    let missing = db
        .test_write_movie_scrape(&[batch.new_file_ids[5]], &scrape)
        .expect("missing");
    for (index, title, tmdb) in [
        (2usize, "FHD Film", 7005u64),
        (3, "HD Film", 7006),
        (4, "SD Film", 7007),
    ] {
        let mut other = movie_scrape(title, Some(tmdb));
        other.year = Some(2023);
        other.genres = vec!["Action".to_string()];
        db.test_write_movie_scrape(&[batch.new_file_ids[index]], &other)
            .expect("bucket movie");
    }

    let show_batch = scan_files(
        db,
        source_b.id,
        &[scanned(
            "show.mkv",
            file_meta_video(100, 1920, 1080, HdrFormat::Sdr),
        )],
    );
    db.write_file_probe(
        show_batch.new_file_ids[0],
        &probe_meta(1920, 1080, HdrFormat::Sdr),
    )
    .expect("probe show file");
    let show = db
        .test_write_show_scrape(&{
            let mut show = show_scrape("Facet Show", Some(7004));
            show.year = Some(2019);
            show.genres = vec!["drama".to_string()];
            show
        })
        .expect("show");
    add_episode(db, show.id, 1, 1, "Pilot", &[show_batch.new_file_ids[0]]);
    db.set_movie_progress(wide.id, 120_000, 600_000, 100)
        .expect("wide progress");
    db.set_movie_progress(qhd.id, 550_000, 600_000, 110)
        .expect("qhd watched");
    let _ = missing;

    assert_eq!(
        resolution_bucket(Some(3840), Some(1600)),
        Some(ResolutionBucket::Uhd4k)
    );
    assert_eq!(
        resolution_bucket(Some(2560), Some(1080)),
        Some(ResolutionBucket::Qhd1440)
    );
    assert_eq!(
        resolution_bucket(Some(1920), Some(800)),
        Some(ResolutionBucket::FullHd1080)
    );
    assert_eq!(
        resolution_bucket(Some(1280), Some(600)),
        Some(ResolutionBucket::Hd720)
    );
    assert_eq!(
        resolution_bucket(Some(640), Some(480)),
        Some(ResolutionBucket::Sd)
    );
    assert_eq!(resolution_bucket(None, Some(1080)), None);

    let facets = db.get_library_facets().expect("facets");
    let query = |filter: LibraryFilter| {
        db.get_library_page(&LibraryQuery {
            filter,
            limit: 100,
            ..Default::default()
        })
        .expect("filtered page")
        .total
    };
    for facet in &facets.types {
        let media_type = match facet.value.as_str() {
            "movie" => MediaType::Movie,
            "show" => MediaType::Show,
            other => panic!("unknown type {other}"),
        };
        assert_eq!(
            facet.count,
            query(LibraryFilter {
                media_type: Some(media_type),
                ..Default::default()
            }),
            "type facet {}",
            facet.value
        );
    }
    for facet in &facets.sources {
        assert_eq!(
            facet.count,
            query(LibraryFilter {
                source_id: Some(facet.source_id),
                ..Default::default()
            }),
            "source facet {}",
            facet.name
        );
    }
    for facet in &facets.watched {
        assert_eq!(
            facet.count,
            query(LibraryFilter {
                watched: Some(facet.value == "watched"),
                ..Default::default()
            }),
            "watched facet {}",
            facet.value
        );
    }
    for facet in &facets.genres {
        assert_eq!(
            facet.count,
            query(LibraryFilter {
                genre: Some(facet.value.clone()),
                ..Default::default()
            }),
            "genre facet {}",
            facet.value
        );
    }
    for facet in &facets.years {
        let year: u16 = facet.value.parse().expect("year");
        assert_eq!(
            facet.count,
            query(LibraryFilter {
                year_min: Some(year),
                year_max: Some(year),
                ..Default::default()
            }),
            "year facet {}",
            facet.value
        );
    }
    for facet in &facets.resolutions {
        let bucket = ResolutionBucket::from_facet_value(&facet.value).expect("bucket");
        assert_eq!(
            facet.count,
            query(LibraryFilter {
                resolution: Some(bucket),
                ..Default::default()
            }),
            "resolution facet {}",
            facet.value
        );
    }
    for facet in &facets.hdr_formats {
        let hdr = crate::util::hdr_from_str(&facet.value).expect("hdr");
        assert_eq!(
            facet.count,
            query(LibraryFilter {
                hdr_format: Some(hdr),
                ..Default::default()
            }),
            "hdr facet {}",
            facet.value
        );
    }
    // Case-variant genres are merged into one facet item.
    let drama_entries: Vec<_> = facets
        .genres
        .iter()
        .filter(|facet| facet.value.eq_ignore_ascii_case("drama"))
        .collect();
    assert_eq!(drama_entries.len(), 1);
    assert_eq!(drama_entries[0].count, 4);
    assert!(facets.resolutions.iter().any(|f| f.value == "1440p"));
    assert_eq!(
        query(LibraryFilter {
            resolution: Some(ResolutionBucket::Uhd4k),
            ..Default::default()
        }),
        1
    );
    // Missing one dimension is unknown and does not match resolution/HDR filters.
    assert_eq!(
        query(LibraryFilter {
            resolution: Some(ResolutionBucket::FullHd1080),
            ..Default::default()
        }),
        2
    );
}

#[test]
fn show_resolution_and_hdr_counts_are_independent_and_combined_filter_uses_one_file() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "comb-a");
    let source_b = create_source(db, "comb-b");
    let batch = scan_files(
        db,
        source_a.id,
        &[
            scanned(
                "res-only.mkv",
                file_meta_video(100, 1920, 1080, HdrFormat::Sdr),
            ),
            scanned("hdr-only.mkv", file_meta(100)),
        ],
    );
    db.write_file_probe(
        batch.new_file_ids[0],
        &probe_meta(1920, 1080, HdrFormat::Sdr),
    )
    .expect("probe res");
    db.write_file_probe(
        batch.new_file_ids[1],
        &FileProbe {
            duration_ms: Some(1000),
            width: None,
            height: None,
            video_codec: None,
            hdr_format: Some(HdrFormat::Hdr10),
            audio_codec: None,
            audio_channels: None,
            bit_rate_bps: None,
            has_atmos: false,
            tracks: Vec::new(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe hdr only");
    let show = db
        .test_write_show_scrape(&show_scrape("Split Count Show", Some(7101)))
        .expect("show");
    let ep1 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(1, "Res", Some(7102)))
        .expect("ep1");
    let ep2 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(2, "Hdr", Some(7103)))
        .expect("ep2");
    db.link_files(
        &[batch.new_file_ids[0]],
        &FileTarget::Episodes(vec![ep1.id]),
        MatchOrigin::Auto,
    )
    .expect("link ep1");
    db.link_files(
        &[batch.new_file_ids[1]],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("link ep2");

    let facets = db.get_library_facets().expect("facets");
    assert!(facets
        .resolutions
        .iter()
        .any(|facet| facet.value == "1080p" && facet.count == 1));
    assert!(facets
        .hdr_formats
        .iter()
        .any(|facet| facet.value == "hdr10" && facet.count == 1));
    let total = |filter: LibraryFilter| {
        db.get_library_page(&LibraryQuery {
            filter,
            limit: 10,
            ..Default::default()
        })
        .expect("page")
        .total
    };
    assert_eq!(
        total(LibraryFilter {
            resolution: Some(ResolutionBucket::FullHd1080),
            ..Default::default()
        }),
        1
    );
    assert_eq!(
        total(LibraryFilter {
            hdr_format: Some(HdrFormat::Hdr10),
            ..Default::default()
        }),
        1
    );
    assert_eq!(
        total(LibraryFilter {
            resolution: Some(ResolutionBucket::FullHd1080),
            hdr_format: Some(HdrFormat::Hdr10),
            ..Default::default()
        }),
        0
    );

    // Same-file requirement across source, resolution and HDR for movies.
    let movie_batch = scan_files(
        db,
        source_a.id,
        &[scanned(
            "m-a.mkv",
            file_meta_video(200, 3840, 1600, HdrFormat::Sdr),
        )],
    );
    db.write_file_probe(
        movie_batch.new_file_ids[0],
        &probe_meta(3840, 1600, HdrFormat::Sdr),
    )
    .expect("probe movie a");
    let movie = db
        .test_write_movie_scrape(
            &[movie_batch.new_file_ids[0]],
            &movie_scrape("Two File Movie", Some(7104)),
        )
        .expect("movie");
    let second = scan_files(
        db,
        source_b.id,
        &[scanned(
            "m-b.mkv",
            file_meta_video(200, 1920, 1080, HdrFormat::Hdr10),
        )],
    );
    db.write_file_probe(
        second.new_file_ids[0],
        &probe_meta(1920, 1080, HdrFormat::Hdr10),
    )
    .expect("probe movie b");
    db.link_files(
        &[second.new_file_ids[0]],
        &FileTarget::Movie(movie.id),
        MatchOrigin::Auto,
    )
    .expect("merge second");
    assert_eq!(
        total(LibraryFilter {
            source_id: Some(source_a.id),
            resolution: Some(ResolutionBucket::Uhd4k),
            hdr_format: Some(HdrFormat::Hdr10),
            ..Default::default()
        }),
        0
    );
    assert_eq!(
        total(LibraryFilter {
            source_id: Some(source_b.id),
            resolution: Some(ResolutionBucket::FullHd1080),
            hdr_format: Some(HdrFormat::Hdr10),
            ..Default::default()
        }),
        1
    );
}

#[test]
fn library_keyword_handles_empty_and_symbol_titles() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "symbol-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("symbol.mkv", file_meta(100)),
            scanned("emoji.mkv", file_meta(100)),
        ],
    );
    let symbol = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &movie_scrape("!!!", Some(7201)))
        .expect("symbol movie");
    let show = db
        .test_write_show_scrape(&show_scrape("🎬", Some(7202)))
        .expect("emoji show");
    add_episode(db, show.id, 1, 1, "Pilot", &[batch.new_file_ids[1]]);

    let total = |keyword: Option<&str>| {
        db.get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                keyword: keyword.map(str::to_string),
                ..Default::default()
            },
            limit: 10,
            ..Default::default()
        })
        .expect("keyword page")
        .total
    };
    assert_eq!(total(None), 2);
    assert_eq!(total(Some("")), 2);
    assert_eq!(total(Some("   ")), 2);
    assert_eq!(total(Some("!!!")), 1);
    let hits = db.find("!!!", 10).expect("symbol search");
    assert!(hits
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == symbol.id));
    let emoji = db.find("🎬", 10).expect("emoji search");
    assert!(emoji
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == show.id));
    assert!(db.find("   ", 10).expect("blank search").media.is_empty());
    assert!(db
        .find("---", 10)
        .expect("punctuation search")
        .media
        .is_empty());
}

#[test]
fn search_ranking_covers_all_actors_and_episode_only_people() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "search-rank");
    let files: Vec<_> = (0..8)
        .map(|index| scanned(&format!("rank-{index}.mkv"), file_meta(100)))
        .collect();
    let batch = scan_files(db, source.id, &files);

    let prefix_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Shared Beginning", Some(7301)),
        )
        .expect("prefix");
    let middle_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[1]],
            &movie_scrape("The Shared Middle", Some(7302)),
        )
        .expect("middle");

    // Two actors beyond a people-list limit of 2 still contribute their
    // alphabetically earlier title to media results.
    let actor_movie = |db: &VeloxDatabase, file: u64, title: &str, tmdb: u64, actor: &str| {
        let mut scrape = movie_scrape(title, Some(tmdb));
        scrape.people = vec![CreditInput {
            name: actor.to_string(),
            tmdb_id: Some(tmdb + 100),
            role: "cast".to_string(),
            department: None,
            character: None,
            order: 1,
        }];
        db.test_write_movie_scrape(&[file], &scrape)
            .expect("actor movie")
    };
    let zzz = actor_movie(
        db,
        batch.new_file_ids[2],
        "ZZZ Actor Work",
        7303,
        "Matched Alice",
    );
    let yyy = actor_movie(
        db,
        batch.new_file_ids[3],
        "YYY Actor Work",
        7304,
        "Matched Bob",
    );
    let aaa = actor_movie(
        db,
        batch.new_file_ids[4],
        "AAA Actor Work",
        7305,
        "Matched Carol",
    );

    let ranked = db.find("shared ", 2).expect("ranked search");
    assert_eq!(ranked.media.len(), 2);
    assert_eq!(ranked.media[0].id, prefix_movie.id);
    assert_eq!(ranked.media[1].id, middle_movie.id);
    assert!(ranked
        .media
        .iter()
        .all(|hit| hit.id != zzz.id && hit.id != aaa.id));

    let actor_ranked = db.find("matched", 2).expect("actor coverage");
    assert_eq!(actor_ranked.media.len(), 2);
    assert_eq!(actor_ranked.media[0].id, aaa.id);
    assert!(actor_ranked.media.iter().any(|hit| hit.id == aaa.id));
    assert!(actor_ranked.media.iter().all(|hit| hit.id != zzz.id));
    let _ = yyy;
    assert_eq!(actor_ranked.people.len(), 2);

    let episode_show = db
        .test_write_show_scrape(&show_scrape("Episode Actor Show", Some(7306)))
        .expect("show");
    let episode = db
        .write_episode_scrape(episode_show.id, 1, &{
            let mut scrape = episode_scrape(1, "Only Episode", Some(7307));
            scrape.people = vec![CreditInput {
                name: "Episode Only Performer".to_string(),
                tmdb_id: Some(7308),
                role: "cast".to_string(),
                department: None,
                character: None,
                order: 1,
            }];
            scrape
        })
        .expect("episode");
    db.link_files(
        &[batch.new_file_ids[5]],
        &FileTarget::Episodes(vec![episode.id]),
        MatchOrigin::Auto,
    )
    .expect("link episode");
    let episode_hit = db.find("episode only", 10).expect("episode actor");
    assert!(episode_hit.media.iter().any(|hit| {
        hit.media_type == MediaType::Show
            && hit.id == episode_show.id
            && hit.matched_person.as_deref() == Some("Episode Only Performer")
    }));
    assert!(episode_hit
        .people
        .iter()
        .any(|person| person.name == "Episode Only Performer"));
}

#[test]
fn person_name_updates_and_blank_imdb_becomes_null() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let first = db
        .upsert_person(&PersonInput {
            name: "Old Performer".to_string(),
            tmdb_id: Some(7401),
            imdb_id: Some("   ".to_string()),
        })
        .expect("first person");
    assert_eq!(first.imdb_id, None);
    let updated = db
        .upsert_person(&PersonInput {
            name: "New Performer".to_string(),
            tmdb_id: Some(7401),
            imdb_id: Some("  ".to_string()),
        })
        .expect("updated person");
    assert_eq!(updated.id, first.id);
    assert_eq!(updated.name, "New Performer");
    assert_eq!(updated.imdb_id, None);
    let stored_search: String = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT name_search FROM people WHERE id = ?1",
            params![first.id as i64],
            |row| row.get(0),
        )
        .expect("name_search");
    assert_eq!(stored_search, "newperformer");

    let source = create_source(db, "blank-imdb");
    let batch = scan_files(db, source.id, &[scanned("blank.mkv", file_meta(100))]);
    let mut scrape = movie_scrape("Blank IMDb Movie", Some(7402));
    scrape.imdb_id = Some("   ".to_string());
    let movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("movie");
    assert_eq!(movie.imdb_id, None);
    let mut show_scrape_data = show_scrape("Blank IMDb Show", Some(7403));
    show_scrape_data.imdb_id = Some("\t".to_string());
    let show = db.test_write_show_scrape(&show_scrape_data).expect("show");
    assert_eq!(show.imdb_id, None);
}

#[test]
fn source_validation_duplicate_purge_and_readd_order() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let mut invalid = source_input("url-invalid", SourceKind::Webdav);
    invalid.address = "https://example.invalid/share?token=x".to_string();
    assert!(matches!(
        db.create_source(&invalid),
        Err(StorageError::InvalidData(_))
    ));
    invalid.address = "https://example.invalid/share#frag".to_string();
    assert!(matches!(
        db.create_source(&invalid),
        Err(StorageError::InvalidData(_))
    ));
    invalid.address = "https://user:pass@example.invalid/share".to_string();
    assert!(matches!(
        db.create_source(&invalid),
        Err(StorageError::InvalidData(_))
    ));
    invalid.address = "not a url".to_string();
    assert!(matches!(
        db.create_source(&invalid),
        Err(StorageError::InvalidData(_))
    ));

    for options in [
        r#"{"password":"x"}"#,
        r#"{"access_token":"x"}"#,
        r#"{"api_key":"x"}"#,
        r#"{"nested":{"secret":"x"}}"#,
    ] {
        invalid.address = "https://example.invalid/share".to_string();
        invalid.options = options.to_string();
        assert!(
            matches!(
                db.create_source(&invalid),
                Err(StorageError::InvalidData(_))
            ),
            "options should reject {options}"
        );
    }
    invalid.options = r#"{"read_only":true}"#.to_string();
    let extra = db.create_source(&invalid).expect("valid url source");
    db.remove_source(extra.id).expect("remove extra");

    let first = create_source(db, "order-a");
    let second = create_source(db, "order-b");
    let third = create_source(db, "order-c");
    let duplicate = db.create_source(&SourceInput {
        ..source_input("order-a", SourceKind::Local)
    });
    assert!(matches!(
        duplicate,
        Err(StorageError::DuplicateSource { id }) if id == first.id
    ));
    db.remove_source(second.id).expect("remove b");
    let restored = db
        .create_source(&source_input("order-b", SourceKind::Local))
        .expect("restore b");
    assert_eq!(restored.id, second.id);
    assert_eq!(
        db.list_sources()
            .expect("sources")
            .iter()
            .map(|source| source.name.as_str())
            .collect::<Vec<_>>(),
        vec!["order-a", "order-c", "order-b"]
    );
    assert_eq!(
        db.list_sources().expect("sources")[2].sort_order,
        third.sort_order + 1
    );

    // Purge deletes the removed source's files, links, progress, media and images.
    let batch = scan_files(
        db,
        second.id,
        &[
            scanned("purge-movie.mkv", file_meta(100)),
            scanned("purge-ep.mkv", file_meta(100)),
        ],
    );
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Purge Movie", Some(7451)),
        )
        .expect("movie");
    let show = db
        .test_write_show_scrape(&show_scrape("Purge Show", Some(7452)))
        .expect("show");
    add_episode(db, show.id, 1, 1, "Purge Episode", &[batch.new_file_ids[1]]);
    db.set_movie_progress(movie.id, 120_000, 600_000, 100)
        .expect("progress");
    db.save_image(
        MediaRef::Movie(movie.id),
        &image(
            ImageKind::Poster,
            Some("https://example.invalid/purge.jpg"),
            Some("cache/purge.jpg"),
            100,
        ),
    )
    .expect("poster");
    db.save_pause_frame(
        batch.new_file_ids[0],
        "cache/purge-pause.jpg",
        Some(300),
        Some(450),
        50,
    )
    .expect("pause");
    db.remove_source(second.id).expect("remove again");
    assert!(db.purge_source(second.id).expect("purge"));
    assert!(!db.purge_source(second.id).expect("purge again"));
    let counts: (i64, i64, i64, i64, i64, i64) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT
                (SELECT COUNT(*) FROM sources WHERE id = ?1),
                (SELECT COUNT(*) FROM files WHERE source_id = ?1),
                (SELECT COUNT(*) FROM movie_files),
                (SELECT COUNT(*) FROM episode_files),
                (SELECT COUNT(*) FROM play_states),
                (SELECT COUNT(*) FROM images)",
            params![second.id as i64],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .expect("counts");
    assert_eq!(counts, (0, 0, 0, 0, 0, 0));
    assert!(db.get_movie(movie.id).expect("get movie").is_none());
    assert!(db.get_show(show.id).expect("get show").is_none());
}

#[test]
fn path_validation_rejects_non_relative_and_backslash_paths() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "paths");
    for bad in [
        "",
        "/abs.mkv",
        "a\\b.mkv",
        "../escape.mkv",
        "a/../b.mkv",
        "C:/drive.mkv",
        "a//b.mkv",
    ] {
        assert!(
            matches!(
                db.register_file(source.id, bad),
                Err(StorageError::InvalidData(_))
            ),
            "register should reject {bad:?}"
        );
    }
    let good = db
        .register_file(source.id, "Movies/Good.mkv")
        .expect("good");
    assert!(good > 0);
    let session = db.begin_scan(source.id).expect("scan");
    for bad in [
        "",
        "/abs.mkv",
        "a\\b.mkv",
        "../escape.mkv",
        "a/../b.mkv",
        "C:/drive.mkv",
    ] {
        let scanned_file = ScannedFile {
            locator: bad.to_string(),
            size_bytes: 1,
            modified_at_epoch_sec: Some(1),
            etag: None,
        };
        let result = db
            .write_scan_batch(session.id, &[scanned_file])
            .expect("scan should skip invalid path");
        assert_eq!(result.skipped.len(), 1, "scan should skip {bad:?}");
        assert_eq!(result.skipped[0].locator, bad);
        assert!(!result.skipped[0].reason.is_empty());
        assert!(result.new_file_ids.is_empty());
    }
    db.abort_scan(session.id).expect("abort");
    for bad in ["/folder", "a\\b", "../folder", "C:/folder"] {
        assert!(
            matches!(
                db.list_folder(source.id, bad),
                Err(StorageError::InvalidData(_))
            ),
            "folder should reject {bad:?}"
        );
    }
    let scan = db.begin_scan(source.id).expect("scan 2");
    db.write_scan_batch(
        scan.id,
        &[ScannedFile {
            locator: "Movies/Good.mkv".to_string(),
            size_bytes: 1,
            modified_at_epoch_sec: Some(1),
            etag: None,
        }],
    )
    .expect("valid batch");
    assert!(matches!(
        db.finish_scan(scan.id, false, &["../bad".to_string()]),
        Err(StorageError::InvalidData(_))
    ));
    db.abort_scan(scan.id).expect("abort 2");
    let bad_image = image(
        ImageKind::Poster,
        Some("https://example.invalid/x.jpg"),
        Some("cache\\x.jpg"),
        1,
    );
    assert!(matches!(
        db.save_image(MediaRef::Movie(1), &bad_image),
        Err(StorageError::InvalidData(_))
    ));
}

#[test]
fn scan_etag_unreadable_folders_and_registered_first_scan() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "scan-rules");
    let registered = db
        .register_file(source.id, "registered/first.mkv")
        .expect("register");
    db.write_conn()
        .expect("write")
        .execute(
            "UPDATE files SET first_seen_at_epoch_sec = 1 WHERE id = ?1",
            params![registered as i64],
        )
        .expect("age registered");
    let session = db.begin_scan(source.id).expect("initial");
    let batch = db
        .write_scan_batch(
            session.id,
            &[
                scanned("root.mkv", file_meta(100)),
                scanned("keep/in.mkv", file_meta(100)),
                scanned("keep2/out.mkv", file_meta(100)),
            ],
        )
        .expect("initial batch");
    db.finish_scan(session.id, false, &[])
        .expect("finish initial");
    let root_file = batch.new_file_ids[0];
    let keep_file = batch.new_file_ids[1];
    let keep2_file = batch.new_file_ids[2];

    // First scan of a registered file counts as new and takes the current time.
    let register_scan = db.begin_scan(source.id).expect("register scan");
    let seen = db
        .write_scan_batch(
            register_scan.id,
            &[
                scanned("root.mkv", file_meta(100)),
                scanned("keep/in.mkv", file_meta(100)),
                scanned("keep2/out.mkv", file_meta(100)),
                scanned("registered/first.mkv", file_meta(200)),
            ],
        )
        .expect("register batch");
    assert_eq!(seen.new_file_ids, vec![registered]);
    assert!(seen.changed_file_ids.is_empty());
    db.finish_scan(register_scan.id, false, &[])
        .expect("finish reg");
    let first_seen: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT first_seen_at_epoch_sec FROM files WHERE id = ?1",
            params![registered as i64],
            |row| row.get(0),
        )
        .expect("first_seen");
    assert!(first_seen > 1);
    let in_library: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT in_library FROM files WHERE id = ?1",
            params![registered as i64],
            |row| row.get(0),
        )
        .expect("in_library");
    assert_eq!(in_library, 1);

    // ETag alone is not a change when modified time is present.
    let mut meta = file_meta(300);
    meta.modified_at_epoch_sec = Some(42);
    meta.etag = Some("etag-a".to_string());
    let base_files = |extra: Vec<ScannedFile>| {
        let mut files = vec![
            scanned("root.mkv", file_meta(100)),
            scanned("keep/in.mkv", file_meta(100)),
            scanned("keep2/out.mkv", file_meta(100)),
            scanned("registered/first.mkv", file_meta(200)),
        ];
        files.extend(extra);
        files
    };
    let mut session = db.begin_scan(source.id).expect("etag scan 1");
    db.write_scan_batch(
        session.id,
        &base_files(vec![scanned("etag-present.mkv", meta.clone())]),
    )
    .expect("etag batch 1");
    db.finish_scan(session.id, false, &[])
        .expect("etag finish 1");
    let etag_file: u64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT id FROM files WHERE locator = 'etag-present.mkv'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .expect("etag file") as u64;
    meta.etag = Some("etag-b".to_string());
    session = db.begin_scan(source.id).expect("etag scan 2");
    let batch = db
        .write_scan_batch(
            session.id,
            &base_files(vec![scanned("etag-present.mkv", meta.clone())]),
        )
        .expect("etag batch 2");
    assert!(batch.changed_file_ids.is_empty());
    assert!(batch.unchanged_file_ids.contains(&etag_file));
    db.finish_scan(session.id, false, &[])
        .expect("etag finish 2");
    // Without modified time, ETag difference does mark the file changed.
    let mut no_modified = file_meta(400);
    no_modified.modified_at_epoch_sec = None;
    no_modified.etag = Some("only-a".to_string());
    session = db.begin_scan(source.id).expect("etag scan 3");
    db.write_scan_batch(
        session.id,
        &base_files(vec![scanned("etag-absent.mkv", no_modified.clone())]),
    )
    .expect("etag batch 3");
    db.finish_scan(session.id, false, &[])
        .expect("etag finish 3");
    no_modified.etag = Some("only-b".to_string());
    session = db.begin_scan(source.id).expect("etag scan 4");
    let batch = db
        .write_scan_batch(
            session.id,
            &base_files(vec![scanned("etag-absent.mkv", no_modified)]),
        )
        .expect("etag batch 4");
    assert_eq!(batch.changed_file_ids.len(), 1);
    db.finish_scan(session.id, false, &[])
        .expect("etag finish 4");

    // Unreadable folders protect by path boundary; root protects everything.
    let registered_only: u64 = {
        let conn = db.write_conn().expect("write");
        conn.execute(
            "INSERT INTO files (source_id, locator, first_seen_at_epoch_sec, seen_in_scan, in_library)
             VALUES (?1, 'unseen/registered.mkv', 1, 0, 0)",
            params![source.id as i64],
        )
        .expect("insert unMarked");
        conn.last_insert_rowid() as u64
    };
    session = db.begin_scan(source.id).expect("unreadable scan");
    db.write_scan_batch(
        session.id,
        &[
            scanned("root.mkv", file_meta(100)),
            scanned("etag-present.mkv", {
                let mut m = file_meta(300);
                m.modified_at_epoch_sec = Some(42);
                m.etag = Some("etag-c".to_string());
                m
            }),
            scanned("etag-absent.mkv", {
                let mut m = file_meta(400);
                m.modified_at_epoch_sec = None;
                m.etag = Some("only-c".to_string());
                m
            }),
            scanned("registered/first.mkv", file_meta(200)),
        ],
    )
    .expect("unreadable batch");
    let finish = db
        .finish_scan(
            session.id,
            false,
            &["keep".to_string(), "registered".to_string()],
        )
        .expect("finish unreadable");
    let missing = |id: u64| -> Option<i64> {
        db.read_conn()
            .expect("read")
            .query_row(
                "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
                params![id as i64],
                |row| row.get(0),
            )
            .expect("missing row")
    };
    assert_eq!(finish.files_marked_missing, 1);
    assert!(missing(keep_file).is_none());
    assert!(missing(keep2_file).is_some());
    assert!(missing(top_file_id(db, source.id, "root.mkv")).is_none());
    assert!(missing(registered_only).is_none());

    session = db.begin_scan(source.id).expect("root scan");
    db.write_scan_batch(
        session.id,
        &[
            scanned("root.mkv", file_meta(100)),
            scanned("etag-present.mkv", {
                let mut m = file_meta(300);
                m.modified_at_epoch_sec = Some(42);
                m.etag = Some("etag-c".to_string());
                m
            }),
            scanned("etag-absent.mkv", {
                let mut m = file_meta(400);
                m.modified_at_epoch_sec = None;
                m.etag = Some("only-c".to_string());
                m
            }),
            scanned("registered/first.mkv", file_meta(200)),
            scanned("keep/in.mkv", file_meta(100)),
        ],
    )
    .expect("root batch");
    db.finish_scan(session.id, false, &[String::new()])
        .expect("finish root unreadable");
    assert!(missing(keep2_file).is_some());
    let _ = (root_file, etag_file);
}

fn top_file_id(db: &VeloxDatabase, source_id: u64, locator: &str) -> u64 {
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT id FROM files WHERE source_id = ?1 AND locator = ?2",
            params![source_id as i64, locator],
            |row| row.get::<_, i64>(0),
        )
        .expect("file id") as u64
}

#[test]
fn rescrape_preserves_cached_image_and_local_images_are_protected() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "images-preserve");
    let batch = scan_files(db, source.id, &[scanned("img.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let mut scrape = movie_scrape("Image Preserve", Some(7501));
    scrape.images = vec![
        ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/same.jpg".to_string()),
            local_path: Some("cache/same.jpg".to_string()),
            width: Some(500),
            height: Some(750),
            size_bytes: 1234,
            last_used_at_epoch_sec: Some(5),
        },
        ImageInput {
            kind: ImageKind::Backdrop,
            remote_url: None,
            local_path: Some("cache/local-backdrop.jpg".to_string()),
            width: Some(1280),
            height: Some(720),
            size_bytes: 77,
            last_used_at_epoch_sec: Some(6),
        },
    ];
    let movie = db
        .test_write_movie_scrape(&[file_id], &scrape)
        .expect("movie");
    let mut bare = movie_scrape("Image Preserve", Some(7501));
    bare.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/same.jpg".to_string()),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 0,
        last_used_at_epoch_sec: Some(20),
    }];
    db.test_write_movie_scrape(&[file_id], &bare)
        .expect("rescrape");
    let images = db.list_images(MediaRef::Movie(movie.id)).expect("images");
    let poster = images
        .iter()
        .find(|img| img.kind == ImageKind::Poster)
        .expect("poster");
    assert_eq!(poster.local_path.as_deref(), Some("cache/same.jpg"));
    assert_eq!(poster.width, Some(500));
    assert_eq!(poster.height, Some(750));
    assert_eq!(poster.size_bytes, 1234);

    // Replacing remote posters does not remove the local built-in backdrop.
    let mut remote_only = movie_scrape("Image Preserve", Some(7501));
    remote_only.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/new.jpg".to_string()),
        local_path: Some("cache/new.jpg".to_string()),
        width: Some(300),
        height: Some(450),
        size_bytes: 50,
        last_used_at_epoch_sec: Some(30),
    }];
    db.test_write_movie_scrape(&[file_id], &remote_only)
        .expect("remote rescrape");
    let images = db.list_images(MediaRef::Movie(movie.id)).expect("images");
    assert!(images
        .iter()
        .any(|img| img.kind == ImageKind::Backdrop && img.remote_url.is_none()));
    assert!(images.iter().any(|img| img.kind == ImageKind::Poster
        && img.remote_url.as_deref() == Some("https://example.invalid/new.jpg")));

    // Local built-ins and pause frames are not evicted or counted as evictable.
    let evicted = db.evict_images(0).expect("evict all");
    assert_eq!(evicted.evicted.len(), 1);
    assert_eq!(evicted.evicted_bytes, 50);
    assert_eq!(evicted.remaining_bytes, 0);
    let images = db.list_images(MediaRef::Movie(movie.id)).expect("images");
    assert!(images
        .iter()
        .any(|img| img.kind == ImageKind::Backdrop && img.local_path.is_some()));
}

#[test]
fn image_eviction_groups_shared_paths_and_returns_unreferenced_paths_once() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    db.save_image(
        MediaRef::Movie(1),
        &ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/a.jpg".to_string()),
            local_path: Some("cache/shared.jpg".to_string()),
            width: Some(10),
            height: Some(10),
            size_bytes: 100,
            last_used_at_epoch_sec: Some(1),
        },
    )
    .expect("shared a");
    db.save_image(
        MediaRef::Movie(2),
        &ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/b.jpg".to_string()),
            local_path: Some("cache/shared.jpg".to_string()),
            width: Some(10),
            height: Some(10),
            size_bytes: 100,
            last_used_at_epoch_sec: Some(2),
        },
    )
    .expect("shared b");
    db.save_image(
        MediaRef::Movie(3),
        &ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/c.jpg".to_string()),
            local_path: Some("cache/other.jpg".to_string()),
            width: Some(10),
            height: Some(10),
            size_bytes: 50,
            last_used_at_epoch_sec: Some(3),
        },
    )
    .expect("other");
    let huge = db.evict_images(u64::MAX).expect("huge");
    assert_eq!(huge.remaining_bytes, 150);
    let first = db.evict_images(50).expect("evict shared");
    assert_eq!(first.evicted.len(), 1);
    assert_eq!(
        first.evicted[0].local_path.as_deref(),
        Some("cache/shared.jpg")
    );
    assert_eq!(first.evicted_bytes, 100);
    assert_eq!(first.remaining_bytes, 50);
    let paths = db.list_local_image_paths().expect("paths");
    assert!(!paths.contains(&"cache/shared.jpg".to_string()));
    assert!(paths.contains(&"cache/other.jpg".to_string()));
    let second = db.evict_images(0).expect("evict other");
    assert_eq!(second.evicted.len(), 1);
    assert_eq!(second.evicted_bytes, 50);
    assert_eq!(second.remaining_bytes, 0);
}

#[test]
fn pause_frames_attach_to_files_resolve_latest_and_cascade_with_file() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "pause-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("movie-a.mkv", file_meta(100)),
            scanned("movie-b.mkv", file_meta(100)),
            scanned("ep-a.mkv", file_meta(100)),
            scanned("ep-b.mkv", file_meta(100)),
        ],
    );
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0], batch.new_file_ids[1]],
            &movie_scrape("Pause Movie", Some(7601)),
        )
        .expect("movie");
    let show = db
        .test_write_show_scrape(&show_scrape("Pause Show", Some(7602)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[2]]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[3]]);
    db.save_play_state(batch.new_file_ids[0], 120_000, 600_000, false, 10)
        .expect("movie a play");
    db.save_play_state(batch.new_file_ids[1], 130_000, 600_000, false, 20)
        .expect("movie b play");
    db.save_play_state(batch.new_file_ids[2], 120_000, 2_400_000, false, 15)
        .expect("ep a play");
    db.save_play_state(batch.new_file_ids[3], 130_000, 2_400_000, false, 25)
        .expect("ep b play");
    db.save_pause_frame(
        batch.new_file_ids[0],
        "cache/pause-a.jpg",
        Some(300),
        Some(450),
        50,
    )
    .expect("frame a");
    let frame_a = db
        .get_file_pause_frame(batch.new_file_ids[0])
        .expect("get frame a")
        .expect("frame a row");
    db.save_pause_frame(
        batch.new_file_ids[1],
        "cache/pause-b.jpg",
        Some(300),
        Some(450),
        60,
    )
    .expect("frame b");
    let frame_b = db
        .get_file_pause_frame(batch.new_file_ids[1])
        .expect("get frame b")
        .expect("frame b row");
    db.save_pause_frame(
        batch.new_file_ids[2],
        "cache/pause-ep-a.jpg",
        Some(300),
        Some(450),
        70,
    )
    .expect("frame ep a");
    let frame_ep_a = db
        .get_file_pause_frame(batch.new_file_ids[2])
        .expect("get frame ep a")
        .expect("frame ep a row");
    db.save_pause_frame(
        batch.new_file_ids[3],
        "cache/pause-ep-b.jpg",
        Some(300),
        Some(450),
        80,
    )
    .expect("frame ep b");
    let frame_ep_b = db
        .get_file_pause_frame(batch.new_file_ids[3])
        .expect("get frame ep b")
        .expect("frame ep b row");
    assert!(matches!(
        db.save_image(
            MediaRef::Movie(movie.id),
            &image(ImageKind::PauseFrame, None, Some("cache/bad.jpg"), 10),
        ),
        Err(StorageError::InvalidData(_))
    ));
    assert_eq!(
        db.get_pause_frame(MediaRef::Movie(movie.id))
            .expect("movie frame")
            .expect("frame")
            .id,
        frame_b.id
    );
    assert_eq!(
        db.get_pause_frame(MediaRef::Episode(ep1.id))
            .expect("ep1 frame")
            .expect("frame a")
            .id,
        frame_ep_a.id
    );
    assert_eq!(
        db.get_pause_frame(MediaRef::Show(show.id))
            .expect("show frame")
            .expect("frame")
            .id,
        frame_ep_b.id
    );
    let continue_items = db.get_continue_watching(10).expect("continue");
    let movie_item = continue_items
        .iter()
        .find(|item| item.movie.as_ref().map(|m| m.id) == Some(movie.id))
        .expect("movie continue");
    assert_eq!(movie_item.file_id, batch.new_file_ids[1]);
    assert_eq!(
        db.get_pause_frame(MediaRef::File(movie_item.file_id))
            .expect("continue frame")
            .expect("frame")
            .id,
        frame_b.id
    );
    assert_eq!(
        db.get_pause_frame(MediaRef::Episode(ep2.id))
            .expect("ep2 frame")
            .expect("frame")
            .id,
        frame_ep_b.id
    );
    assert_eq!(
        db.list_images(MediaRef::Movie(movie.id))
            .expect("movie images")
            .len(),
        0
    );
    // Deleting the file removes its pause frame through the trigger.
    db.write_conn()
        .expect("write")
        .execute(
            "DELETE FROM files WHERE id = ?1",
            params![batch.new_file_ids[1] as i64],
        )
        .expect("delete file");
    assert!(db.get_image(frame_b.id).expect("image").is_none());
    assert_eq!(
        db.get_pause_frame(MediaRef::Movie(movie.id))
            .expect("movie frame after delete")
            .expect("frame")
            .id,
        frame_a.id
    );
}

#[test]
fn episode_swap_auto_empty_skip_manual_detach_and_unmatched_rules() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "episode-swap");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("swap-a.mkv", file_meta(100)),
            scanned("swap-b.mkv", file_meta(100)),
            scanned("manual-detach.mkv", file_meta(100)),
        ],
    );
    let f1 = batch.new_file_ids[0];
    let f2 = batch.new_file_ids[1];
    let f3 = batch.new_file_ids[2];
    let show = db
        .test_write_show_scrape(&show_scrape("Swap Show", Some(7701)))
        .expect("show");
    let ep1 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(1, "Episode One", Some(7702)))
        .expect("ep1");
    let ep2 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(2, "Episode Two", Some(7703)))
        .expect("ep2");
    db.link_files(
        &[f1],
        &FileTarget::Episodes(vec![ep1.id]),
        MatchOrigin::Auto,
    )
    .expect("link f1");
    db.link_files(
        &[f2],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("link f2");
    db.link_files(
        &[f3],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("link f3");

    db.write_show_match(
        &[
            ShowFile {
                file_id: f1,
                season_number: 1,
                episode_numbers: vec![2],
            },
            ShowFile {
                file_id: f2,
                season_number: 1,
                episode_numbers: vec![1],
            },
        ],
        &show_scrape("Swap Show", Some(7701)),
        MatchOrigin::Auto,
    )
    .expect("swap match");
    let still_one = db.get_episode(ep1.id).expect("ep1").expect("one");
    let still_two = db.get_episode(ep2.id).expect("ep2").expect("two");
    assert_eq!(still_one.title, "Episode One");
    assert_eq!(still_one.tmdb_id, Some(7702));
    assert_eq!(still_two.title, "Episode Two");
    assert_eq!(still_two.tmdb_id, Some(7703));
    assert_eq!(episode_id_by_number(db, show.id, 1, 1), ep1.id);
    assert_eq!(episode_id_by_number(db, show.id, 1, 2), ep2.id);

    // Auto with empty episode list leaves the file linked to its old episode.
    let out = db
        .write_show_match(
            &[ShowFile {
                file_id: f1,
                season_number: 1,
                episode_numbers: Vec::new(),
            }],
            &show_scrape("Other Show", Some(7704)),
            MatchOrigin::Auto,
        )
        .expect("auto empty");
    assert!(out.linked.is_empty());
    assert_eq!(out.skipped, vec![f1]);
    assert_eq!(
        db.read_conn()
            .expect("read")
            .query_row(
                "SELECT COUNT(*) FROM episode_files WHERE file_id = ?1 AND episode_id = ?2",
                params![f1 as i64, ep2.id as i64],
                |row| row.get::<_, i64>(0),
            )
            .expect("link check"),
        1
    );

    // Manual with empty episode list explicitly detaches.
    db.write_show_match(
        &[ShowFile {
            file_id: f3,
            season_number: 1,
            episode_numbers: Vec::new(),
        }],
        &show_scrape("Swap Show", Some(7701)),
        MatchOrigin::Manual,
    )
    .expect("manual detach");
    let links: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM episode_files WHERE file_id = ?1",
            params![f3 as i64],
            |row| row.get(0),
        )
        .expect("detach links");
    assert_eq!(links, 0);
    assert_eq!(
        db.read_conn()
            .expect("read")
            .query_row(
                "SELECT match_state FROM files WHERE id = ?1",
                params![f3 as i64],
                |row| row.get::<_, String>(0),
            )
            .expect("state"),
        "manual"
    );
    let _ = FileMatchState::Manual;

    // Unmatched rules: episode number 0 excluded, show external id suppresses
    // episode placeholders, server-managed files are excluded.
    let no_external_show = db
        .test_write_show_scrape(&show_scrape("No External Show", None))
        .expect("no external");
    let ep_num_zero = db
        .write_episode_scrape(no_external_show.id, 1, &episode_scrape(0, "Zero", None))
        .expect("ep0");
    db.link_files(
        &[f1],
        &FileTarget::Episodes(vec![ep_num_zero.id]),
        MatchOrigin::Manual,
    )
    .ok();
    let local_batch = scan_files(
        db,
        source.id,
        &[scanned("local-unmatched.mkv", file_meta(100))],
    );
    db.mark_match_attempted(&local_batch.new_file_ids)
        .expect("mark auto");
    let recognized_show = db
        .test_write_show_scrape(&show_scrape("Recognized Show", Some(7710)))
        .expect("recognized");
    let placeholder = db
        .write_episode_scrape(recognized_show.id, 1, &{
            let mut scrape = episode_scrape(1, "", None);
            scrape.tmdb_id = None;
            scrape
        })
        .expect("placeholder");
    db.write_conn()
        .expect("write")
        .execute(
            "UPDATE episodes SET match_status = 'unmatched' WHERE id = ?1",
            params![placeholder.id as i64],
        )
        .expect("mark placeholder unmatched");
    let server_input = SourceInput {
        kind: SourceKind::Jellyfin,
        name: "server-source".to_string(),
        address: "https://jellyfin.example.invalid".to_string(),
        options: String::new(),
        credential_ref: None,
    };
    let server = db.create_source(&server_input).expect("server source");
    let server_batch = scan_files(db, server.id, &[scanned("server.mkv", file_meta(100))]);
    db.mark_match_attempted(&server_batch.new_file_ids)
        .expect("mark server auto");
    let unmatched = db.get_unmatched_media().expect("unmatched");
    assert!(unmatched
        .episodes
        .iter()
        .all(|episode| episode.id != placeholder.id && episode.id != ep_num_zero.id));
    assert!(unmatched
        .files
        .iter()
        .all(|file| file.source_id != server.id && file.id != server_batch.new_file_ids[0]));
    assert!(unmatched
        .files
        .iter()
        .any(|file| file.id == local_batch.new_file_ids[0]));
    let _ = ep1;
}

#[test]
fn adjacent_episodes_skip_same_file_and_revision_tracks_writes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let initial = db
        .get_library_page(&LibraryQuery::default())
        .expect("empty page");
    assert_eq!(initial.revision, 0);
    let source = create_source(db, "adjacent");
    let source2 = create_source(db, "adjacent-more");
    let source3 = create_source(db, "adjacent-extra");
    let _ = (source2, source3);
    let after_source = db
        .get_library_page(&LibraryQuery::default())
        .expect("page after source");
    assert!(after_source.revision > initial.revision);
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("pair.mkv", file_meta(100)),
            scanned("ep3.mkv", file_meta(100)),
            scanned("ep4.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("Adjacent Show", Some(7801)))
        .expect("show");
    let ep1 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(1, "One", Some(7802)))
        .expect("ep1");
    let ep2 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(2, "Two", Some(7803)))
        .expect("ep2");
    let ep3 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(3, "Three", Some(7804)))
        .expect("ep3");
    let ep4 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(4, "Four", Some(7805)))
        .expect("ep4");
    let pair_file = batch.new_file_ids[0];
    db.link_files(
        &[pair_file],
        &FileTarget::Episodes(vec![ep1.id, ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("link pair");
    db.link_files(
        &[batch.new_file_ids[1]],
        &FileTarget::Episodes(vec![ep3.id]),
        MatchOrigin::Auto,
    )
    .expect("link ep3");
    db.link_files(
        &[batch.new_file_ids[2]],
        &FileTarget::Episodes(vec![ep4.id]),
        MatchOrigin::Auto,
    )
    .expect("link ep4");
    let by_episode = db
        .get_adjacent_episodes(ep1.id, None)
        .expect("by episode")
        .expect("episode");
    assert_eq!(by_episode.next.expect("next").id, ep2.id);
    let by_file = db
        .get_adjacent_episodes(ep1.id, Some(pair_file))
        .expect("by file")
        .expect("episode");
    assert_eq!(by_file.next.expect("next").id, ep3.id);

    let before_write = db
        .get_library_page(&LibraryQuery::default())
        .expect("before")
        .revision;
    db.save_play_state(pair_file, 120_000, 600_000, false, 500)
        .expect("save state");
    let after_write = db
        .get_library_page(&LibraryQuery::default())
        .expect("after")
        .revision;
    assert!(after_write > before_write);
    let after_read = db
        .get_library_page(&LibraryQuery::default())
        .expect("read")
        .revision;
    assert_eq!(after_read, after_write);
    assert_eq!(ep3.id, episode_id_by_number(db, show.id, 1, 3));
    assert_eq!(ep4.id, episode_id_by_number(db, show.id, 1, 4));
    assert_eq!(
        db.get_episode_progress(ep1.id)
            .expect("p")
            .expect("row")
            .position_ms,
        120_000
    );
}

#[test]
fn sort_key_pinyin_and_trigger_sync() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "sort-source");
    let files: Vec<_> = (0..7)
        .map(|index| scanned(&format!("sort-{index}.mkv"), file_meta(100)))
        .collect();
    let batch = scan_files(db, source.id, &files);
    let titles = [
        "The Alpha",
        "A Beta",
        "第 10 部",
        "第 2 部",
        "落潮星球",
        "2001 Space",
        "Zulu Original",
    ];
    let mut ids = Vec::new();
    for (index, title) in titles.iter().enumerate() {
        let mut scrape = movie_scrape(title, Some(7900 + index as u64));
        if *title == "Zulu Original" {
            scrape.sort_title = Some("Alpha Custom".to_string());
        }
        let movie = db
            .test_write_movie_scrape(&[batch.new_file_ids[index]], &scrape)
            .expect("movie");
        ids.push(movie.id);
    }
    let page = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::Title,
            direction: SortDirection::Asc,
            limit: 20,
            ..Default::default()
        })
        .expect("sorted page");
    let ordered_titles: Vec<_> = page.items.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(
        ordered_titles,
        vec![
            "The Alpha",
            "Zulu Original",
            "A Beta",
            "第 2 部",
            "第 10 部",
            "落潮星球",
            "2001 Space",
        ]
    );
    let letters: Vec<_> = page
        .items
        .iter()
        .map(|item| item.index_letter.as_str())
        .collect();
    assert_eq!(letters, vec!["A", "A", "B", "D", "D", "L", "#"]);
    let travel_id = ids[4];
    for keyword in ["luochao", "lcxq"] {
        let hits = db.find(keyword, 10).expect("pinyin search");
        assert!(hits
            .media
            .iter()
            .any(|hit| hit.media_type == MediaType::Movie && hit.id == travel_id));
        let filtered = db
            .get_library_page(&LibraryQuery {
                filter: LibraryFilter {
                    keyword: Some(keyword.to_string()),
                    ..Default::default()
                },
                limit: 10,
                ..Default::default()
            })
            .expect("pinyin filter");
        assert_eq!(filtered.total, 1);
    }
    let (sort_key, full, initials): (String, String, String) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT sort_key, title_pinyin, title_initials FROM movies WHERE id = ?1",
            params![travel_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("stored sort fields");
    assert_eq!(sort_key, "luochaoxingqiu");
    // The likely spelling comes first, the other readings after it.
    assert_eq!(full.split('\u{1f}').next(), Some("luochaoxingqiu"));
    assert_eq!(initials.split('\u{1f}').next(), Some("lcxq"));

    let show = db
        .test_write_show_scrape(&show_scrape("Trigger Show", Some(7950)))
        .expect("show");
    let episode = db
        .write_episode_scrape(
            show.id,
            1,
            &episode_scrape(1, "Trigger Episode", Some(7951)),
        )
        .expect("episode");
    db.link_files(
        &[batch.new_file_ids[0]],
        &FileTarget::Episodes(vec![episode.id]),
        MatchOrigin::Auto,
    )
    .expect("link");
    let other_show = db
        .test_write_show_scrape(&show_scrape("Trigger Show Two", Some(7952)))
        .expect("show2");
    db.write_conn()
        .expect("write")
        .execute(
            "UPDATE episodes SET show_id = ?1, season_number = 7 WHERE id = ?2",
            params![other_show.id as i64, episode.id as i64],
        )
        .expect("move episode");
    let (copy_show, copy_season): (i64, i64) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT show_id, season_number FROM episode_files WHERE episode_id = ?1",
            params![episode.id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("copy row");
    assert_eq!(copy_show as u64, other_show.id);
    assert_eq!(copy_season, 7);
}

#[test]
fn rescrape_preserves_custom_sort_title() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "sort-title");
    let batch = scan_files(db, source.id, &[scanned("custom-sort.mkv", file_meta(100))]);
    let mut scrape = movie_scrape("Original Title", Some(7960));
    scrape.sort_title = Some("My Custom Sort".to_string());
    let movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("movie");
    scrape.title = "Changed Title".to_string();
    scrape.sort_title = None;
    let updated = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("rescrape");
    assert_eq!(updated.id, movie.id);
    assert_eq!(updated.sort_title, "My Custom Sort");
    let stored_key: String = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT sort_key FROM movies WHERE id = ?1",
            params![movie.id as i64],
            |row| row.get(0),
        )
        .expect("sort key");
    assert_eq!(stored_key, "my custom sort");
}

#[test]
fn the_library_filter_finds_a_title_by_any_reading() {
    let db = VeloxDatabase::open(":memory:").expect("open");
    let source = create_source(&db, "films");
    let files = [
        scanned("long/night.mkv", file_meta(100)),
        scanned("trip/walker.mkv", file_meta(100)),
    ];
    let batch = scan_files(&db, source.id, &files);
    for (file, title) in batch.new_file_ids.iter().zip(["长夜行", "旅人"]) {
        db.test_write_movie_scrape(&[*file], &movie_scrape(title, None))
            .expect("movie");
    }
    for (keyword, total) in [
        ("changye", 1),
        ("zhangye", 1),
        ("zyx", 1),
        ("lvren", 1),
        ("lüren", 1),
        ("luren", 0),
        // A match still has to start a spelling.
        ("yexing", 0),
    ] {
        let page = db
            .get_library_page(&LibraryQuery {
                filter: LibraryFilter {
                    keyword: Some(keyword.to_string()),
                    ..Default::default()
                },
                limit: 10,
                ..Default::default()
            })
            .expect("page");
        assert_eq!(page.total, total, "{keyword}");
    }
}
