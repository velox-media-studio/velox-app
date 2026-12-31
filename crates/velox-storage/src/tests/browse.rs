//! The queries behind the library wall: categories, the extra filters,
//! scrubber sections, the overview and continue watching.

use super::*;

const DAY: i64 = 86_400;
const NOW: i64 = 1_800_000_000;

/// Writes a movie with one file and returns `(file_id, movie_id)`.
fn movie(db: &VeloxDatabase, source: u64, title: &str, genres: &[&str]) -> (u64, u64) {
    movie_with(db, source, title, |scrape| {
        scrape.genres = genres.iter().map(|g| g.to_string()).collect();
    })
}

fn movie_with(
    db: &VeloxDatabase,
    source: u64,
    title: &str,
    change: impl FnOnce(&mut MovieScrape),
) -> (u64, u64) {
    let batch = scan_more(db, source, &format!("{title}.mkv"));
    let mut scrape = movie_scrape(title, None);
    change(&mut scrape);
    let movie = db
        .test_write_movie_scrape(&[batch], &scrape)
        .expect("movie");
    (batch, movie.id)
}

/// Adds one library file to a source. A scan would mark the others missing.
fn scan_more(db: &VeloxDatabase, source: u64, locator: &str) -> u64 {
    let folder = locator.rsplit_once('/').map_or("", |(folder, _)| folder);
    let conn = db.write_conn().expect("write conn");
    conn.execute(
        "INSERT INTO files (
            source_id, locator, folder, size_bytes,
            first_seen_at_epoch_sec, seen_in_scan, in_library
         ) VALUES (?1, ?2, ?3, 1000, 0, 1, 1)",
        params![source as i64, locator, folder],
    )
    .expect("file");
    conn.last_insert_rowid() as u64
}

/// A show with `episodes` episodes in season 1; returns `(show_id, files)`.
fn show(
    db: &VeloxDatabase,
    source: u64,
    title: &str,
    genres: &[&str],
    episodes: u32,
) -> (u64, Vec<u64>) {
    let mut scrape = show_scrape(title, None);
    scrape.genres = genres.iter().map(|g| g.to_string()).collect();
    let show = db.test_write_show_scrape(&scrape).expect("show");
    let files = (1..=episodes)
        .map(|number| {
            let file = scan_more(db, source, &format!("{title}/E{number}.mkv"));
            add_episode(db, show.id, 1, number, "Episode", &[file]);
            file
        })
        .collect();
    (show.id, files)
}

fn sql(db: &VeloxDatabase, statement: &str) {
    db.write_conn()
        .expect("write conn")
        .execute_batch(statement)
        .expect("sql");
}

fn set_file(db: &VeloxDatabase, file: u64, hdr: &str, width: u32, height: u32) {
    sql(
        db,
        &format!(
            "UPDATE files SET hdr_format = '{hdr}', width = {width}, height = {height}
             WHERE id = {file}"
        ),
    );
}

fn page(db: &VeloxDatabase, filter: LibraryFilter) -> LibraryPage {
    db.get_library_page_at(
        &LibraryQuery {
            filter,
            sort: LibrarySort::Title,
            direction: SortDirection::Asc,
            limit: 200,
            offset: 0,
            poster_badges: false,
        },
        NOW,
    )
    .expect("page")
}

fn titles(db: &VeloxDatabase, filter: LibraryFilter) -> Vec<String> {
    let page = page(db, filter);
    assert_eq!(page.total as usize, page.items.len());
    page.items.into_iter().map(|item| item.title).collect()
}

fn of(category: LibraryCategory) -> LibraryFilter {
    LibraryFilter {
        category: Some(category),
        ..Default::default()
    }
}

#[test]
fn categories_do_not_overlap_and_add_up() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    movie(db, source, "Alder", &["Drama"]);
    movie(db, source, "Birch", &["Drama", "动画"]);
    show(db, source, "Cedar", &["Comedy"], 1);
    show(db, source, "Dogwood", &["  ANIME "], 1);

    assert_eq!(titles(db, of(LibraryCategory::Movie)), ["Alder"]);
    assert_eq!(titles(db, of(LibraryCategory::Show)), ["Cedar"]);
    assert_eq!(
        titles(db, of(LibraryCategory::Animation)),
        ["Birch", "Dogwood"]
    );
    assert_eq!(titles(db, LibraryFilter::default()).len(), 4);

    // Together with the older filters.
    let both = |media_type, category| {
        titles(
            db,
            LibraryFilter {
                media_type: Some(media_type),
                category: Some(category),
                ..Default::default()
            },
        )
    };
    assert_eq!(
        both(MediaType::Show, LibraryCategory::Animation),
        ["Dogwood"]
    );
    assert_eq!(both(MediaType::Movie, LibraryCategory::Movie), ["Alder"]);
    assert!(both(MediaType::Movie, LibraryCategory::Show).is_empty());
    assert!(both(MediaType::Show, LibraryCategory::Movie).is_empty());
    let drama = LibraryFilter {
        genre: Some("Drama".into()),
        category: Some(LibraryCategory::Animation),
        ..Default::default()
    };
    assert_eq!(titles(db, drama), ["Birch"]);
}

#[test]
fn animation_genre_names_in_several_languages() {
    for name in [
        "动画",
        "動畫",
        "动漫",
        "動漫",
        "卡通",
        "动画片",
        "Animation",
        "ANIMATION",
        " anime\u{3000}",
        "Cartoon",
        "アニメ",
        "アニメーション",
        "ｱﾆﾒ",
        "애니메이션",
        "Animación",
        "Animacio\u{301}n",
        "Animazione",
        "Animação",
        "мультфильм",
    ] {
        assert!(crate::category::is_animation_genre(name), "{name:?}");
    }
    for name in ["", "Drama", "Animal", "画", "Documentary", "动作"] {
        assert!(!crate::category::is_animation_genre(name), "{name:?}");
    }
}

#[test]
fn the_category_follows_the_genres_that_are_written_last() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    let (file, _) = movie_with(db, source, "Elm", |scrape| {
        scrape.genres = vec!["卡通".into()];
        scrape.tmdb_id = Some(9001);
    });
    assert_eq!(titles(db, of(LibraryCategory::Animation)), ["Elm"]);
    let mut scrape = movie_scrape("Elm", Some(9001));
    scrape.genres = vec!["Drama".into()];
    db.test_write_movie_scrape(&[file], &scrape).expect("again");
    assert!(titles(db, of(LibraryCategory::Animation)).is_empty());
    assert_eq!(titles(db, of(LibraryCategory::Movie)), ["Elm"]);
}

#[test]
fn long_unwatched_stacks_with_filters_and_pages() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    let (_, old) = movie(db, source, "Alder", &["Drama"]);
    let (_, edge) = movie(db, source, "Birch", &["Animation"]);
    let (_, fresh) = movie(db, source, "Cedar", &["Drama"]);
    let (opened_file, opened) = movie(db, source, "Dogwood", &["Drama"]);
    let (old_show, _) = show(db, source, "Elm", &["Drama"], 2);
    let (started_show, files) = show(db, source, "Fir", &["Drama"], 2);
    for (table, id, age) in [
        ("movies", old, 90),
        ("movies", edge, 30),
        ("movies", fresh, 29),
        ("movies", opened, 90),
        ("shows", old_show, 31),
        ("shows", started_show, 90),
    ] {
        set_added_at(db, table, id, NOW - age * DAY);
    }
    db.save_play_state(opened_file, 5_000, 600_000, false, NOW - DAY)
        .expect("opened");
    db.save_play_state(files[1], 5_000, 600_000, false, NOW - DAY)
        .expect("started");

    let long = LibraryFilter {
        long_unwatched_days: Some(30),
        ..Default::default()
    };
    assert_eq!(titles(db, long.clone()), ["Alder", "Birch", "Elm"]);
    let animation = LibraryFilter {
        category: Some(LibraryCategory::Animation),
        ..long.clone()
    };
    assert_eq!(titles(db, animation), ["Birch"]);
    let watched = LibraryFilter {
        watched: Some(true),
        ..long.clone()
    };
    assert!(titles(db, watched).is_empty());

    let second = db
        .get_library_page_at(
            &LibraryQuery {
                filter: long,
                sort: LibrarySort::Title,
                direction: SortDirection::Asc,
                limit: 2,
                offset: 2,
                poster_badges: false,
            },
            NOW,
        )
        .expect("second page");
    assert_eq!(second.total, 3);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].title, "Elm");
}

#[test]
fn any_hdr_takes_every_format_but_sdr() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    for (title, hdr) in [
        ("Alder", "hdr10"),
        ("Birch", "hdr10_plus"),
        ("Cedar", "hlg"),
        ("Dogwood", "dolby_vision"),
        ("Elm", "sdr"),
    ] {
        let (file, _) = movie(db, source, title, &[]);
        set_file(db, file, hdr, 1920, 1080);
    }
    movie(db, source, "Fir", &[]);
    let (_, files) = show(db, source, "Ginkgo", &[], 2);
    set_file(db, files[1], "hlg", 3840, 2160);

    let hdr = LibraryFilter {
        any_hdr: true,
        ..Default::default()
    };
    assert_eq!(
        titles(db, hdr.clone()),
        ["Alder", "Birch", "Cedar", "Dogwood", "Ginkgo"]
    );
    let uhd = LibraryFilter {
        resolution: Some(ResolutionBucket::Uhd4k),
        ..hdr.clone()
    };
    assert_eq!(titles(db, uhd), ["Ginkgo"]);
    let one = LibraryFilter {
        hdr_format: Some(HdrFormat::Hlg),
        ..hdr
    };
    assert_eq!(titles(db, one), ["Cedar", "Ginkgo"]);
}

fn sections(
    db: &VeloxDatabase,
    sort: LibrarySort,
    direction: SortDirection,
    offset: i32,
) -> Vec<(SectionLabel, u64)> {
    let result = db
        .get_library_sections_at(&LibraryFilter::default(), sort, direction, offset, NOW)
        .expect("sections");
    let page = page(db, LibraryFilter::default());
    assert_eq!(result.total, page.total);
    assert_eq!(result.revision, page.revision);
    result
        .sections
        .into_iter()
        .map(|section| (section.label, section.start_index))
        .collect()
}

#[test]
fn sections_by_title_put_the_rest_last_both_ways() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    for title in ["Cedar", "1984 Harbour", "alder", "Aspen", "雾港", "★"] {
        movie(db, source, title, &[]);
    }
    let letter = |l: &str| SectionLabel::Letter(l.into());
    assert_eq!(
        sections(db, LibrarySort::Title, SortDirection::Asc, 0),
        [
            (letter("A"), 0),
            (letter("C"), 2),
            (letter("W"), 3),
            (letter("#"), 4)
        ]
    );
    assert_eq!(
        sections(db, LibrarySort::Title, SortDirection::Desc, 0),
        [
            (letter("W"), 0),
            (letter("C"), 1),
            (letter("A"), 2),
            (letter("#"), 4)
        ]
    );
}

#[test]
fn sections_by_year_and_rating_keep_unknown_ones_together() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    for (title, year, rating) in [
        ("Alder", Some(2020), Some(8.04)),
        ("Birch", Some(2020), Some(7.96)),
        ("Cedar", Some(1999), Some(7.5)),
        ("Dogwood", None, None),
        ("Elm", None, None),
    ] {
        movie_with(db, source, title, |scrape| {
            scrape.year = year;
            scrape.rating = rating;
        });
    }
    let year = SectionLabel::Year;
    assert_eq!(
        sections(db, LibrarySort::Year, SortDirection::Desc, 0),
        [
            (year(Some(2020)), 0),
            (year(Some(1999)), 2),
            (year(None), 3)
        ]
    );
    assert_eq!(
        sections(db, LibrarySort::Year, SortDirection::Asc, 0),
        [
            (year(Some(1999)), 0),
            (year(Some(2020)), 1),
            (year(None), 3)
        ]
    );
    // One step per tenth, the way the card shows a rating.
    let rating = SectionLabel::Rating;
    assert_eq!(
        sections(db, LibrarySort::Rating, SortDirection::Desc, 0),
        [
            (rating(Some(8.0)), 0),
            (rating(Some(7.5)), 2),
            (rating(None), 3)
        ]
    );
}

#[test]
fn sections_by_month_use_the_callers_time_zone() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    // 2027-01-01T00:00:00Z, half an hour before it, and 2024-02-29T12:00Z.
    let new_year = 1_798_761_600;
    for (title, added) in [
        ("Alder", new_year),
        ("Birch", new_year - 1_800),
        ("Cedar", 1_709_208_000),
    ] {
        let (_, id) = movie(db, source, title, &[]);
        set_added_at(db, "movies", id, added);
    }
    let month = |year, month| SectionLabel::Month { year, month };
    let by_month = |offset| sections(db, LibrarySort::AddedAt, SortDirection::Desc, offset);
    assert_eq!(
        by_month(0),
        [
            (month(2027, 1), 0),
            (month(2026, 12), 1),
            (month(2024, 2), 2)
        ]
    );
    assert_eq!(by_month(60), [(month(2027, 1), 0), (month(2024, 2), 2)]);
    assert_eq!(by_month(-1), [(month(2026, 12), 0), (month(2024, 2), 2)]);
}

#[test]
fn sections_of_nothing_and_requests_without_sections() {
    let t = TestDb::new();
    let db = t.inner();
    assert!(sections(db, LibrarySort::Title, SortDirection::Asc, 0).is_empty());
    let ask = |sort, offset| {
        db.get_library_sections(&LibraryFilter::default(), sort, SortDirection::Asc, offset)
    };
    assert!(matches!(
        ask(LibrarySort::LastPlayed, 0),
        Err(StorageError::InvalidData(_))
    ));
    for offset in [1_441, -1_441, i32::MIN] {
        assert!(matches!(
            ask(LibrarySort::AddedAt, offset),
            Err(StorageError::InvalidData(_))
        ));
    }
}

#[test]
fn overview_without_any_source() {
    let t = TestDb::new();
    let overview = t.inner().get_library_overview().expect("overview");
    assert!(!overview.has_sources);
    assert_eq!(overview.all_count, 0);
    assert!(overview.years.is_empty() && overview.genres.is_empty());
    assert!(overview.offline_sources.is_empty());
    assert_eq!(overview.unrecognized, None);
}

#[test]
fn overview_counts_categories_years_and_genres() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    movie_with(db, source, "Alder", |s| {
        s.year = Some(1999);
        s.genres = vec!["Drama".into(), "drama".into()];
    });
    movie_with(db, source, "Birch", |s| {
        s.year = None;
        s.genres = vec!["动画".into()];
    });
    show(db, source, "Cedar", &["DRAMA", "Comedy"], 1);

    let overview = db.get_library_overview().expect("overview");
    assert!(overview.has_sources);
    assert_eq!(
        (
            overview.all_count,
            overview.movie_count,
            overview.show_count,
            overview.animation_count
        ),
        (3, 1, 1, 1)
    );
    assert_eq!(
        overview.years,
        [
            YearCount {
                year: 2020,
                count: 1
            },
            YearCount {
                year: 1999,
                count: 1
            }
        ]
    );
    let genres: Vec<(String, u64)> = overview
        .genres
        .iter()
        .map(|g| (g.genre.to_ascii_lowercase(), g.count))
        .collect();
    assert_eq!(
        genres,
        [
            ("drama".into(), 2),
            ("comedy".into(), 1),
            ("动画".into(), 1)
        ]
    );
    assert_eq!(overview.unrecognized, None);
    assert_eq!(
        overview.revision,
        page(db, LibraryFilter::default()).revision
    );
}

#[test]
fn offline_sources_only_count_what_cannot_be_played_elsewhere() {
    let t = TestDb::new();
    let db = t.inner();
    let near = create_source(db, "Near box").id;
    let far = db
        .create_source(&source_input("Far box", SourceKind::Smb))
        .expect("far")
        .id;
    movie(db, far, "Alder", &[]);
    // A copy of the same film on the reachable source.
    movie_with(db, far, "Birch", |s| s.tmdb_id = Some(77));
    let copy = scan_more(db, near, "Birch copy.mkv");
    db.test_write_movie_scrape(&[copy], &movie_scrape("Birch", Some(77)))
        .expect("copy");
    // One episode of the show is still here.
    let (show_id, _) = show(db, far, "Cedar", &[], 2);
    let near_episode = scan_more(db, near, "Cedar E3.mkv");
    add_episode(db, show_id, 1, 3, "Third", &[near_episode]);
    show(db, far, "Dogwood", &[], 2);
    assert!(db
        .get_library_overview()
        .expect("online")
        .offline_sources
        .is_empty());

    db.set_source_available(far, false).expect("offline");
    let overview = db.get_library_overview().expect("overview");
    assert_eq!(
        overview.offline_sources,
        [OfflineSource {
            source_id: far,
            name: "Far box".into(),
            affected_count: 2
        }]
    );
    let unplayable = page(db, LibraryFilter::default())
        .items
        .iter()
        .filter(|item| !item.available)
        .count();
    assert_eq!(unplayable, 2);

    db.set_source_available(near, false).expect("offline");
    let counts: Vec<u64> = db
        .get_library_overview()
        .expect("both")
        .offline_sources
        .iter()
        .map(|source| source.affected_count)
        .collect();
    assert_eq!(counts, [2, 4]);
}

#[test]
fn scanned_videos_without_a_single_title_are_summed_up() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Attic").id;
    db.set_library_folders(
        source,
        &[
            LibraryFolderRule {
                path: String::new(),
                included: false,
                kind: FolderKind::Auto,
            },
            LibraryFolderRule {
                path: "Films".into(),
                included: true,
                kind: FolderKind::Auto,
            },
        ],
    )
    .expect("rules");
    assert_eq!(db.get_library_overview().expect("new").unrecognized, None);
    scan_files(
        db,
        source,
        &[
            scanned("Films/one.mkv", file_meta(1000)),
            scanned("Films/deeper/two.mkv", file_meta(1000)),
            scanned("Other/three.mkv", file_meta(1000)),
        ],
    );
    assert_eq!(
        db.get_library_overview().expect("scanned").unrecognized,
        Some(UnrecognizedSummary {
            source_id: source,
            source_name: "Attic".into(),
            folder: "Films".into(),
            video_count: 2,
        })
    );
    movie(db, source, "Films/Alder", &[]);
    assert_eq!(db.get_library_overview().expect("one").unrecognized, None);
}

fn continuing(db: &VeloxDatabase) -> ContinueWatchingItem {
    let mut items = db.get_continue_watching(10).expect("continue");
    assert_eq!(items.len(), 1);
    items.remove(0)
}

fn previous(item: &ContinueWatchingItem) -> Option<(u32, u32)> {
    item.previous_season_number
        .zip(item.previous_episode_number)
}

#[test]
fn a_finished_episode_is_named_until_the_next_one_is_started() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    let (_, files) = show(db, source, "Cedar", &[], 7);

    db.save_play_state(files[4], 300_000, 600_000, false, NOW - 100)
        .expect("halfway");
    let item = continuing(db);
    assert_eq!(item.action.kind, PlayActionKind::Resume);
    assert_eq!(previous(&item), None);

    db.save_play_state(files[4], 600_000, 600_000, true, NOW - 50)
        .expect("finished");
    let item = continuing(db);
    assert_eq!(item.episode.as_ref().map(|e| e.episode_number), Some(6));
    assert_eq!(item.position_ms, 0);
    assert_eq!(item.action.kind, PlayActionKind::Play);
    assert_eq!(item.last_activity_at_epoch_sec, NOW - 50);
    assert_eq!(previous(&item), Some((1, 5)));

    db.save_play_state(files[5], 120_000, 600_000, false, NOW)
        .expect("next started");
    let item = continuing(db);
    assert_eq!(item.position_ms, 120_000);
    assert_eq!(previous(&item), None);
}

#[test]
fn a_file_holding_two_episodes_names_the_second_and_movies_name_none() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "Shelf").id;
    let (show_id, _) = show(db, source, "Cedar", &[], 0);
    let double = scan_more(db, source, "Cedar/E1E2.mkv");
    add_episode(db, show_id, 1, 1, "One", &[double]);
    add_episode(db, show_id, 1, 2, "Two", &[double]);
    let third = scan_more(db, source, "Cedar/E3.mkv");
    add_episode(db, show_id, 1, 3, "Three", &[third]);
    db.save_play_state(double, 600_000, 600_000, true, NOW - 50)
        .expect("finished");
    assert_eq!(previous(&continuing(db)), Some((1, 2)));

    let (file, _) = movie(db, source, "Alder", &[]);
    db.save_play_state(file, 120_000, 600_000, false, NOW)
        .expect("movie");
    let items = db.get_continue_watching(10).expect("continue");
    assert_eq!(items.len(), 2);
    assert!(items[0].movie.is_some());
    assert_eq!(previous(&items[0]), None);
}
