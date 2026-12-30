//! A show of forty seasons of twenty-five episodes opens with what each row
//! shows of its file, without a read per episode.

use super::*;

#[test]
fn a_show_of_a_thousand_episodes_opens_within_100ms() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    db.write_conn()
        .expect("write conn")
        .execute_batch(
            "BEGIN;
             INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec)
             VALUES (7, 'local', 'Near', '/near', 1, 0);
             WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 999)
             INSERT INTO files (id, source_id, locator, size_bytes, duration_ms, width, height,
                                hdr_format, has_atmos, first_seen_at_epoch_sec, in_library)
             SELECT i + 1, 7, 'show/' || (i / 25 + 1) || '/' || (i % 25 + 1) || '.mkv',
                    1000000 + i, 1800000, 3840, 2160, 'hdr10', i % 2, 0, 1
             FROM n;
             INSERT INTO shows (id, title, sort_title, sort_key, added_at_epoch_sec)
             VALUES (1, 'Long Show', 'long show', 'l long show', 0);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 40)
             INSERT INTO seasons (id, show_id, season_number) SELECT i, 1, i FROM n;
             INSERT INTO episodes (id, show_id, season_id, season_number, episode_number,
                                   title, added_at_epoch_sec)
             SELECT id, 1, (id - 1) / 25 + 1, (id - 1) / 25 + 1, (id - 1) % 25 + 1, 'episode', 0
             FROM files;
             INSERT INTO episode_files (file_id, episode_id) SELECT id, id FROM files;
             COMMIT;",
        )
        .expect("fill");

    // CPU time of this thread ignores a busy machine.
    let start = velox_test_support::thread_cpu_time();
    let detail = db.get_show_detail(1).expect("detail").expect("show");
    let ms = (velox_test_support::thread_cpu_time() - start).as_secs_f64() * 1_000.0;
    println!("get_show_detail, 1000 episodes: {ms:.1} ms");

    assert_eq!(detail.seasons.len(), 40);
    assert!(detail.seasons.iter().all(|s| s.episodes.len() == 25));
    let second = &detail.seasons[0].episodes[1];
    assert_eq!(second.file_id, Some(2));
    assert_eq!(second.source_id, Some(7));
    assert_eq!(second.locator.as_deref(), Some("show/1/2.mkv"));
    assert_eq!(second.size_bytes, Some(1_000_001));
    assert_eq!(second.resolution, Some(ResolutionBucket::Uhd4k));
    assert_eq!(second.hdr_format, Some(HdrFormat::Hdr10));
    assert!(second.has_atmos);
    assert!(!detail.seasons[0].episodes[0].has_atmos);
    // Worked out from size and length when the header gave none.
    assert_eq!(second.bit_rate_bps, Some(1_000_001 * 8 * 1000 / 1_800_000));
    assert!(ms < 100.0, "{ms:.1} ms");
}
