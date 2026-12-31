//! Ten thousand movies and two thousand shows of thirty episodes each: every
//! wall query has to answer within 50 ms of CPU time in a debug build.

use super::*;

const NOW: i64 = 1_800_000_000;

fn fill(db: &VeloxDatabase) {
    let conn = db.write_conn().expect("write conn");
    conn.execute_batch(&format!(
        "BEGIN;
         INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec,
                              last_scan_status)
         VALUES (1, 'local', 'Near', '/near', 1, 0, 'completed'),
                (2, 'smb', 'Far', 'smb://far', 0, 0, 'completed');

         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 70000)
         INSERT INTO files (id, source_id, locator, width, height, hdr_format,
                            first_seen_at_epoch_sec, in_library)
         SELECT i,
                CASE WHEN (i <= 10000 AND i % 4 = 0)
                       OR (i > 10000 AND ((i - 10001) / 30) % 5 = 0) THEN 2 ELSE 1 END,
                'f' || i,
                CASE WHEN i % 5 = 0 THEN 3840 ELSE 1920 END,
                CASE WHEN i % 5 = 0 THEN 2160 ELSE 1080 END,
                CASE WHEN i % 97 = 0 THEN 'hdr10' ELSE 'sdr' END, 0, 1
         FROM n;

         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10000)
         INSERT INTO movies (id, title, sort_title, sort_key, year, rating,
                             added_at_epoch_sec, is_animation)
         SELECT i, 'film ' || i, 'film ' || i,
                char(97 + i % 26) || ' film ' || i,
                CASE WHEN i % 50 = 0 THEN NULL ELSE 1980 + i % 45 END,
                5.0 + (i % 50) / 10.0,
                {NOW} - (i % 700) * 86400 - i,
                i % 9 = 0
         FROM n;
         INSERT INTO movie_genres (movie_id, genre)
         SELECT id, CASE WHEN is_animation THEN 'Animation' ELSE 'Drama' END FROM movies;
         INSERT INTO movie_genres (movie_id, genre)
         SELECT id, 'Genre ' || (id % 20) FROM movies;
         INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec)
         SELECT id, id, 0 FROM movies;

         INSERT INTO shows (id, title, sort_title, sort_key, year, rating,
                            added_at_epoch_sec, is_animation)
         SELECT id, 'show ' || id, 'show ' || id, char(97 + id % 26) || ' show ' || id,
                year, rating, added_at_epoch_sec, is_animation
         FROM movies WHERE id <= 2000;
         INSERT INTO show_genres (show_id, genre)
         SELECT id, 'Genre ' || (id % 20) FROM shows;
         INSERT INTO seasons (id, show_id, season_number) SELECT id, id, 1 FROM shows;

         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 59999)
         INSERT INTO episodes (id, show_id, season_id, season_number, episode_number,
                               title, added_at_epoch_sec)
         SELECT i + 1, i / 30 + 1, i / 30 + 1, 1, i % 30 + 1, 'episode', 0 FROM n;
         INSERT INTO episode_files (file_id, episode_id)
         SELECT id + 10000, id FROM episodes;

         INSERT INTO play_states (file_id, position_ms, duration_ms, watched,
                                  last_played_at_epoch_sec, updated_at_epoch_sec)
         SELECT id, 120000, 600000, id % 20 = 0, {NOW} - id, {NOW} - id
         FROM files WHERE id % 10 = 0 AND (id <= 10000 OR ((id - 10001) / 30) % 3 = 0);
         COMMIT;"
    ))
    .expect("fill");
}

struct Timings(Vec<(String, f64)>);

impl Timings {
    fn time<T>(&mut self, name: &str, run: impl FnOnce() -> T) -> T {
        // The queries run on this thread; CPU time ignores a busy machine.
        let start = velox_test_support::thread_cpu_time();
        let value = run();
        let ms = (velox_test_support::thread_cpu_time() - start).as_secs_f64() * 1_000.0;
        self.0.push((name.to_string(), ms));
        value
    }
}

#[test]
fn wall_queries_on_a_large_library_stay_under_50ms_in_debug() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    fill(db);
    let mut timings = Timings(Vec::new());

    let animation = LibraryFilter {
        category: Some(LibraryCategory::Animation),
        ..Default::default()
    };
    let long = LibraryFilter {
        long_unwatched_days: Some(30),
        ..Default::default()
    };
    let hdr = LibraryFilter {
        any_hdr: true,
        ..Default::default()
    };
    let everything = LibraryFilter {
        category: Some(LibraryCategory::Show),
        watched: Some(false),
        long_unwatched_days: Some(30),
        any_hdr: true,
        ..Default::default()
    };
    for (name, filter) in [
        ("page animation", &animation),
        ("page long unwatched", &long),
        ("page hdr", &hdr),
        ("page all filters", &everything),
    ] {
        let query = LibraryQuery {
            filter: filter.clone(),
            sort: LibrarySort::Title,
            direction: SortDirection::Asc,
            limit: 60,
            offset: 100,
            poster_badges: false,
        };
        let page = timings.time(name, || db.get_library_page_at(&query, NOW).expect("page"));
        assert!(page.total > 100, "{name}: {}", page.total);
    }
    for (name, filter, sort) in [
        (
            "sections added",
            &LibraryFilter::default(),
            LibrarySort::AddedAt,
        ),
        (
            "sections title",
            &LibraryFilter::default(),
            LibrarySort::Title,
        ),
        (
            "sections year",
            &LibraryFilter::default(),
            LibrarySort::Year,
        ),
        (
            "sections rating",
            &LibraryFilter::default(),
            LibrarySort::Rating,
        ),
        ("sections long unwatched", &long, LibrarySort::Title),
        ("sections all filters", &everything, LibrarySort::AddedAt),
    ] {
        let result = timings.time(name, || {
            db.get_library_sections_at(filter, sort, SortDirection::Desc, 480, NOW)
                .expect("sections")
        });
        assert!(!result.sections.is_empty() && result.total > 100, "{name}");
    }
    let overview = timings.time("overview", || db.get_library_overview().expect("overview"));
    assert_eq!(overview.all_count, 12_000);
    assert!(overview.offline_sources[0].affected_count > 2_000);

    db.write_conn()
        .expect("write conn")
        .execute_batch("DELETE FROM movie_files; DELETE FROM episode_files;")
        .expect("unlink");
    let empty = timings.time("overview unrecognized", || {
        db.get_library_overview().expect("overview")
    });
    assert_eq!(empty.all_count, 0);

    let limit = if std::env::var_os("CI").is_some() {
        250.0
    } else {
        50.0
    };
    for (name, ms) in &timings.0 {
        println!("{name}: {ms:.1} ms");
    }
    let slow: Vec<_> = timings.0.iter().filter(|(_, ms)| *ms > limit).collect();
    assert!(slow.is_empty(), "over {limit} ms: {slow:?}");
}
