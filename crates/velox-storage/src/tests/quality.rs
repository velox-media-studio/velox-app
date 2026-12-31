//! Picture and sound facts: what is stored, and the badges read back from it.

use super::*;
use crate::MediaInfoResult;
use velox_model::library::{
    resolution_bucket, RESOLUTION_1080_MIN_LONG, RESOLUTION_1080_MIN_SHORT,
    RESOLUTION_1440_MIN_LONG, RESOLUTION_1440_MIN_SHORT, RESOLUTION_4K_MIN_LONG,
    RESOLUTION_4K_MIN_SHORT, RESOLUTION_720_MIN_LONG, RESOLUTION_720_MIN_SHORT,
};
use velox_model::quality::{AudioKind, QualityBadge};

use QualityBadge::{
    DolbyAtmos, DolbyVision, DtsX, FrameRate, Hd1080, Hd720, Hdr10, Hdr10Plus, Surround71, Uhd4k,
};

fn rich_probe() -> FileProbe {
    FileProbe {
        frame_rate_milli: Some(59_940),
        has_hdr10_plus: true,
        best_audio: Some(AudioKind::Atmos),
        best_audio_channels: Some(8),
        ..probe_meta(3840, 2160, HdrFormat::DolbyVision)
    }
}

fn local(size: u64) -> FileMetadata {
    FileMetadata {
        width: None,
        height: None,
        hdr_format: None,
        audio_channels: None,
        ..file_meta(size)
    }
}

fn badges(db: &VeloxDatabase, file_id: u64) -> Vec<QualityBadge> {
    db.get_file_detail(file_id)
        .expect("detail")
        .expect("file")
        .badges
}

#[test]
fn facts_are_written_cleared_when_the_file_changes_and_read_again() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "facts");
    let name = "Test.Clip.720p.mkv";
    scan_files(db, source.id, &[scanned(name, local(1000))]);
    let file_id = db.list_folder(source.id, "").expect("folder")[0].file_id;
    db.test_write_movie_scrape(&[file_id], &movie_scrape("Test Clip", Some(1)))
        .expect("movie");
    let full = vec![
        Uhd4k,
        DolbyVision,
        Hdr10Plus,
        DolbyAtmos,
        Surround71,
        FrameRate { fps: 60 },
    ];
    assert_eq!(badges(db, file_id), vec![Hd720], "unread: from the name");

    db.write_file_probe(file_id, &rich_probe()).expect("probe");
    assert_eq!(badges(db, file_id), full);

    scan_files(db, source.id, &[scanned(name, local(2000))]);
    assert_eq!(badges(db, file_id), vec![Hd720], "changed: cleared");

    let targets = db.media_info_targets(&[file_id]).expect("targets");
    assert_eq!(targets.len(), 1, "a changed file is read again");
    db.write_media_info(&[MediaInfoResult {
        file_id,
        size_bytes: targets[0].size_bytes,
        modified_at_epoch_sec: targets[0].modified_at_epoch_sec,
        probe: Some(rich_probe()),
    }])
    .expect("write");
    assert_eq!(badges(db, file_id), full);
}

#[test]
fn a_file_that_cannot_be_read_keeps_the_badges_of_its_name() {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "unreadable");
    scan_files(db, source.id, &[scanned("Test.Clip.720p.mkv", local(1000))]);
    let file_id = db.list_folder(source.id, "").expect("folder")[0].file_id;
    db.test_write_movie_scrape(&[file_id], &movie_scrape("Test Clip", None))
        .expect("movie");
    let target = db.media_info_targets(&[file_id]).expect("targets")[0].clone();
    db.write_media_info(&[MediaInfoResult {
        file_id,
        size_bytes: target.size_bytes,
        modified_at_epoch_sec: target.modified_at_epoch_sec,
        probe: None,
    }])
    .expect("write");
    assert_eq!(badges(db, file_id), vec![Hd720]);
}

/// What a file with these values has after the schema changed: not read
/// again yet, with the size, range and channels read before.
#[test]
fn values_kept_without_a_header_read_count_and_the_name_fills_the_rest() {
    let t = TestDb::new();
    let db = t.inner();
    db.write_conn()
        .expect("write conn")
        .execute_batch(
            "INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec)
             VALUES (7, 'local', 'Near', '/near', 1, 0);
             INSERT INTO files (id, source_id, locator, size_bytes, width, height, hdr_format,
                                audio_channels, first_seen_at_epoch_sec, in_library, probed)
             VALUES (1, 7, 'Test.Clip.720p.Atmos.5.1.60fps.mkv', 10, 3840, 2160,
                     'dolby_vision', 8, 0, 1, 0),
                    (2, 7, 'Test.Clip.HDR10+.DTS-X.7.1.mkv', 10, 1920, 1080, 'sdr',
                     NULL, 0, 1, 0);",
        )
        .expect("fill");
    assert_eq!(
        badges(db, 1),
        vec![
            Uhd4k,
            DolbyVision,
            DolbyAtmos,
            Surround71,
            FrameRate { fps: 60 }
        ]
    );
    // No HDR10+ on a picture known to be SDR.
    assert_eq!(badges(db, 2), vec![Hd1080, DtsX, Surround71]);
    let folder = db.list_folder(7, "").expect("folder");
    let first = folder.iter().find(|f| f.file_id == 1).expect("file");
    assert_eq!(first.quality.expect("facts").badges(), badges(db, 1));
}

/// One film with two files, one show with two episodes, one file outside the
/// library.
fn fill_cards(db: &VeloxDatabase) {
    db.write_conn()
        .expect("write conn")
        .execute_batch(
            "BEGIN;
             INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec)
             VALUES (7, 'local', 'Near', '/near', 1, 0);
             INSERT INTO files (id, source_id, locator, size_bytes, width, height, hdr_format,
                                first_seen_at_epoch_sec, in_library, probed)
             VALUES (1, 7, 'a.mkv', 10, 1920, 1080, 'sdr', 0, 1, 1),
                    (2, 7, 'b.mkv', 20, 3840, 2160, 'hdr10', 0, 1, 1),
                    (3, 7, 'e1.mkv', 10, 1920, 1080, 'sdr', 0, 1, 1),
                    (4, 7, 'e2.mkv', 20, 3840, 2160, 'dolby_vision', 0, 1, 1),
                    (5, 7, 'Home.Clip.720p.mkv', 20, NULL, NULL, NULL, 0, 0, 0);
             INSERT INTO movies (id, title, sort_title, sort_key, added_at_epoch_sec)
             VALUES (1, 'Film', 'film', 'l film', 0);
             INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec)
             VALUES (1, 1, 0), (2, 1, 0);
             INSERT INTO shows (id, title, sort_title, sort_key, added_at_epoch_sec)
             VALUES (1, 'Show', 'show', 'l show', 0);
             INSERT INTO seasons (id, show_id, season_number) VALUES (1, 1, 1);
             INSERT INTO episodes (id, show_id, season_id, season_number, episode_number,
                                   title, added_at_epoch_sec)
             VALUES (1, 1, 1, 1, 1, 'one', 0), (2, 1, 1, 1, 2, 'two', 0);
             INSERT INTO episode_files (file_id, episode_id) VALUES (3, 1), (4, 2);
             COMMIT;",
        )
        .expect("fill");
}

#[test]
fn cards_get_poster_badges_only_when_asked() {
    let t = TestDb::new();
    let db = t.inner();
    fill_cards(db);

    let plain = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(plain.items.len(), 2);
    assert!(plain.items.iter().all(|item| item.badges.is_empty()));

    let page = db
        .get_library_page(&LibraryQuery {
            poster_badges: true,
            ..LibraryQuery::default()
        })
        .expect("page");
    let of = |title: &str| {
        let item = page.items.iter().find(|item| item.title == title);
        item.expect("card").badges.clone()
    };
    assert_eq!(of("Film"), vec![Uhd4k, Hdr10]);
    assert_eq!(of("Show"), vec![Uhd4k, DolbyVision]);
}

#[test]
fn files_outside_the_library_have_facts_and_are_read_when_played() {
    let t = TestDb::new();
    let db = t.inner();
    fill_cards(db);

    let files = db.list_folder(7, "").expect("folder");
    let quality = |name: &str| {
        let file = files.iter().find(|f| f.locator == name).expect("file");
        file.quality.map(|facts| facts.badges())
    };
    assert_eq!(quality("b.mkv"), Some(vec![Uhd4k, Hdr10]));
    assert_eq!(quality("Home.Clip.720p.mkv"), None);

    assert!(db.media_info_targets(&[5]).expect("targets").is_empty());
    let played = db.played_media_info_targets(&[5]).expect("targets");
    assert_eq!(played.len(), 1);
    let linked = db.played_media_info_targets(&[1]).expect("targets");
    assert!(linked.is_empty(), "library files are read the usual way");
}

#[test]
fn the_filter_puts_every_size_where_the_badge_does() {
    let t = TestDb::new();
    let conn = t.inner().write_conn().expect("conn");
    let sql = format!("SELECT {}", crate::library::resolution_sql("?1", "?2"));
    let mut stmt = conn.prepare(&sql).expect("prepare");
    let thresholds = [
        RESOLUTION_4K_MIN_LONG,
        RESOLUTION_4K_MIN_SHORT,
        RESOLUTION_1440_MIN_LONG,
        RESOLUTION_1440_MIN_SHORT,
        RESOLUTION_1080_MIN_LONG,
        RESOLUTION_1080_MIN_SHORT,
        RESOLUTION_720_MIN_LONG,
        RESOLUTION_720_MIN_SHORT,
    ];
    let mut sizes = vec![None, Some(0), Some(1), Some(10_000)];
    for t in thresholds {
        sizes.extend([Some(t - 1), Some(t), Some(t + 1)]);
    }
    for &width in &sizes {
        for &height in &sizes {
            let from_sql: i64 = stmt
                .query_row(rusqlite::params![width, height], |row| row.get(0))
                .expect("query");
            let from_rust = resolution_bucket(width, height).map_or(-1, |b| b as i64);
            assert_eq!(from_sql, from_rust, "{width:?} x {height:?}");
        }
    }
}

#[test]
fn poster_badges_of_a_page_in_ten_thousand_films() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    db.write_conn()
        .expect("write conn")
        .execute_batch(
            "BEGIN;
             INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec)
             VALUES (7, 'local', 'Near', '/near', 1, 0);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10000)
             INSERT INTO files (id, source_id, locator, size_bytes, width, height, hdr_format,
                                first_seen_at_epoch_sec, in_library, probed)
             SELECT i, 7, i || '.mkv', i, 3840, 2160, 'hdr10', i, 1, 1 FROM n;
             INSERT INTO movies (id, title, sort_title, sort_key, added_at_epoch_sec)
             SELECT id, 'Film ' || id, 'film ' || id, 'l film ' || id, id FROM files;
             INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec)
             SELECT id, id, 0 FROM files;
             COMMIT;",
        )
        .expect("fill");

    let time = |poster_badges: bool| {
        let query = LibraryQuery {
            poster_badges,
            ..LibraryQuery::default()
        };
        let start = velox_test_support::thread_cpu_time();
        for _ in 0..20 {
            let page = db.get_library_page(&query).expect("page");
            assert_eq!(page.items[0].badges.is_empty(), !poster_badges);
        }
        (velox_test_support::thread_cpu_time() - start).as_secs_f64() * 50.0
    };
    time(true); // Warms the cache, so that neither side pays for it.
    let (without, with) = (time(false), time(true));
    println!(
        "page of 50 in 10000 films: {without:.2} ms, with badges {with:.2} ms, extra {:.2} ms",
        with - without
    );
    assert!(with - without < 50.0, "{without:.2} ms -> {with:.2} ms");
}
