use super::*;
use rusqlite::params;
use velox_model::library::*;

#[test]
fn merge_show_duplicate_transfers_preferences_and_recomputes_added() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "merge-show");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("s1.mkv", file_meta(100)),
            scanned("s2.mkv", file_meta(200)),
        ],
    );
    let file_a = batch.new_file_ids[0];
    let file_b = batch.new_file_ids[1];
    let show_a = db
        .write_show_match(
            &[ShowFile {
                file_id: file_a,
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Merge Show A", Some(4501)),
            MatchOrigin::Auto,
        )
        .expect("show a")
        .item
        .expect("show a item");
    let show_b = db
        .write_show_match(
            &[ShowFile {
                file_id: file_b,
                season_number: 1,
                episode_numbers: vec![2],
            }],
            &show_scrape("Merge Show B", Some(4502)),
            MatchOrigin::Auto,
        )
        .expect("show b")
        .item
        .expect("show b item");
    {
        let conn = db.write_conn().expect("write");
        conn.execute(
            "UPDATE files SET first_seen_at_epoch_sec = 1000 WHERE id = ?1",
            params![file_a as i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE files SET first_seen_at_epoch_sec = 2000 WHERE id = ?1",
            params![file_b as i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE episodes SET first_file_added_at_epoch_sec = 1000 WHERE show_id = ?1",
            params![show_a.id as i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE episodes SET first_file_added_at_epoch_sec = 2000 WHERE show_id = ?1",
            params![show_b.id as i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE shows SET added_at_epoch_sec = 1000, latest_episode_added_at_epoch_sec = 1000 WHERE id = ?1",
            params![show_a.id as i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE shows SET added_at_epoch_sec = 2000, latest_episode_added_at_epoch_sec = 2000 WHERE id = ?1",
            params![show_b.id as i64],
        )
        .unwrap();
    }
    db.save_track_preference(&TrackPreference {
        scope_id: format!("show:{}", show_a.id),
        preferred_audio_lang: Some("jpn".to_string()),
        preferred_audio_track_id: Some(1),
        preferred_subtitle_lang: Some("eng".to_string()),
        preferred_subtitle_track_id: Some(2),
        subtitles_enabled: true,
        preferred_subtitle_lang_2: None,
        preferred_subtitle_track_id_2: None,
    })
    .expect("save pref");
    db.merge_show_duplicate(show_a.id, show_b.id)
        .expect("merge show");
    assert!(db.get_show(show_a.id).expect("old show").is_none());
    let merged = db.get_show(show_b.id).expect("show b").expect("exists");
    assert_eq!(merged.added_at_epoch_sec, 1000);
    let pref = db
        .get_track_preference(&format!("show:{}", show_b.id))
        .expect("pref")
        .expect("transferred preference");
    assert_eq!(pref.preferred_audio_lang.as_deref(), Some("jpn"));
    assert!(db
        .get_track_preference(&format!("show:{}", show_a.id))
        .expect("old pref")
        .is_none());
    let conn = db.read_conn().expect("read");
    let latest: i64 = conn
        .query_row(
            "SELECT latest_episode_added_at_epoch_sec FROM shows WHERE id = ?1",
            params![show_b.id as i64],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(latest, 2000);
}

#[test]
fn prune_tmdb_cache_removes_rows_older_than_thirty_days() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let now = 1_800_000_000_i64;
    let cutoff = now - 30 * 24 * 3600;
    db.set_tmdb_show_cache(901, "en-US", cutoff - 10, "{\"old\":true}")
        .expect("old show");
    db.set_tmdb_show_cache(902, "en-US", cutoff + 10, "{\"old\":false}")
        .expect("new show");
    db.set_tmdb_season_cache(901, 1, "en-US", cutoff - 10, "{\"old\":true}")
        .expect("old season");
    db.set_tmdb_season_cache(902, 1, "en-US", cutoff + 10, "{\"old\":false}")
        .expect("new season");
    db.prune_tmdb_cache(cutoff).expect("prune");
    assert!(db.get_tmdb_show_cache(901, "en-US").expect("get").is_none());
    assert!(db.get_tmdb_show_cache(902, "en-US").expect("get").is_some());
    assert!(db
        .get_tmdb_season_cache(901, 1, "en-US")
        .expect("get")
        .is_none());
    assert!(db
        .get_tmdb_season_cache(902, 1, "en-US")
        .expect("get")
        .is_some());
}
