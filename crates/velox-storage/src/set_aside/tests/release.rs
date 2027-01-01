//! What the release of version 1 means for databases that exist already.

use super::*;

/// Version 1 as the last build handed out before the release created it.
const PRE_RELEASE: &str = include_str!("pre_release_v1.sql");
const PRE_RELEASE_FINGERPRINT: i32 = 1545799608;

const ROWS: &str = "
    INSERT INTO sources (kind, name, address, created_at_epoch_sec)
        VALUES ('webdav', 'One', 'a', 1), ('webdav', 'Two', 'b', 1);
    INSERT INTO files (source_id, locator, duration_ms, first_seen_at_epoch_sec,
                       probed, in_library)
        VALUES (1, 'Films/a.mkv', 1000, 1, 1, 1);
    INSERT INTO movies (title, sort_title, added_at_epoch_sec) VALUES ('A', 'a', 1);
    INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec) VALUES (1, 1, 1);
    INSERT INTO play_states (file_id, position_ms, duration_ms, last_played_at_epoch_sec,
                             updated_at_epoch_sec)
        VALUES (1, 500, 1000, 5, 5);
    INSERT INTO track_choices (scope_id, slot, choice, source_id)
        VALUES ('file:1', 'audio', '{\"language\":\"eng\"}', 1);
    INSERT INTO files (source_id, locator, duration_ms, first_seen_at_epoch_sec,
                       probed, in_library)
        VALUES (1, 'Films/b.mkv', 2000, 1, 1, 1);
    INSERT INTO play_states (file_id, position_ms, duration_ms, watched, updated_at_epoch_sec)
        VALUES (2, 0, 2000, 1, 6);
    INSERT INTO pinned_folders (source_id, path) VALUES (1, 'Films');
    INSERT INTO settings (key, value, updated_at_epoch_sec) VALUES ('playback.speed', '1.5', 1);
    UPDATE movies SET match_status = 'manual';
";

pub(super) fn pre_release(path: &Path) {
    let connection = Connection::open(path).unwrap();
    connection.execute_batch(PRE_RELEASE).unwrap();
    connection.execute_batch(ROWS).unwrap();
    connection
        .execute_batch(&format!(
            "PRAGMA user_version = 1;
             PRAGMA application_id = {PRE_RELEASE_FINGERPRINT};"
        ))
        .unwrap();
}

fn text(path: &Path, sql: &str) -> String {
    Connection::open(path)
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

/// Every row of [`ROWS`], in one line.
fn library(path: &Path) -> String {
    text(
        path,
        "SELECT concat_ws('|',
            (SELECT group_concat(name || '@' || address, ',') FROM sources),
            (SELECT group_concat(locator || ':' || duration_ms, ',') FROM files),
            (SELECT title || ' ' || match_status FROM movies),
            (SELECT file_id || '>' || movie_id FROM movie_files),
            (SELECT group_concat(position_ms || '/' || duration_ms || ' ' || watched, ',')
                FROM play_states),
            (SELECT source_id || ':' || path FROM pinned_folders),
            (SELECT value FROM settings WHERE key = 'playback.speed'),
            (SELECT scope_id || ' ' || slot || ' ' || choice FROM track_choices))",
    )
}

fn number(path: &Path, sql: &str) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

#[test]
fn a_released_database_is_upgraded_where_it_is() {
    let folder = Folder::new();
    let path = folder.database();
    let mut connection = Connection::open(&path).unwrap();
    schema::migrate_to_v1(&mut connection).unwrap();
    connection.execute_batch(ROWS).unwrap();
    drop(connection);
    let before = folder.0.join("before.sqlite");
    fs::copy(&path, &before).unwrap();

    set_aside_if_stale(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), fs::read(&before).unwrap());

    let mut connection = Connection::open(&path).unwrap();
    schema::migrate(&mut connection).unwrap();
    drop(connection);
    // Every row of every table, in the columns version 1 has.
    assert_eq!(
        super::carry::rows(&path, &before),
        super::carry::rows(&before, &before)
    );

    drop(VeloxDatabase::open(&path).unwrap());
    assert!(folder.set_aside().is_empty());
    assert_eq!(library(&path), library(&before));
    assert_eq!(number(&path, "PRAGMA user_version"), 2);
}

#[test]
fn a_pre_release_library_is_carried_over() {
    // The copy of the statements is the one that build ran.
    let hash = PRE_RELEASE.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    assert_eq!(hash as i32, PRE_RELEASE_FINGERPRINT);
    let folder = Folder::new();
    let path = folder.database();
    pre_release(&path);
    let before = library(&path);

    drop(VeloxDatabase::open(&path).unwrap());

    assert_eq!(library(&path), before);
    assert_eq!(folder.set_aside().len(), 1);
    assert_eq!(
        number(&path, "PRAGMA application_id"),
        i64::from(schema::UNRELEASED_V2_FINGERPRINT)
    );
    // What the release added starts out filled.
    assert_eq!(number(&path, "SELECT count(DISTINCT uuid) FROM sources"), 2);
    assert_eq!(number(&path, "SELECT count(*) FROM sync_config"), 1);
}

#[test]
fn a_pre_release_library_is_carried_before_it_is_upgraded() {
    let folder = Folder::new();
    let path = folder.database();
    pre_release(&path);
    let before = library(&path);

    set_aside_if_stale(&path).unwrap();
    assert_eq!(number(&path, "PRAGMA user_version"), 1);

    // Version 1 is there already, so only the later step runs.
    let mut connection = Connection::open(&path).unwrap();
    schema::migrate(&mut connection).unwrap();
    drop(connection);

    assert_eq!(library(&path), before);
    assert_eq!(text(&path, "SELECT max(display_name) FROM files"), "");
    // An upgraded database is past replacing, whatever it was carried from.
    set_aside_if_stale(&path).unwrap();
    assert_eq!(folder.set_aside().len(), 1);
    assert_eq!(number(&path, "PRAGMA user_version"), 2);
}

/// What the first start after an update costs the owner of a large library.
#[test]
#[ignore = "a timing, run with --release --nocapture"]
fn upgrading_a_large_released_library() {
    let folder = Folder::new();
    let path = folder.database();
    let mut connection = Connection::open(&path).unwrap();
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .unwrap();
    schema::migrate_to_v1(&mut connection).unwrap();
    connection.execute_batch(super::carry::LARGE).unwrap();
    // The released build had worked off its search queue.
    connection
        .execute_batch("DELETE FROM search_dirty")
        .unwrap();
    drop(connection);
    let before = folder.0.join("before.sqlite");
    fs::copy(&path, &before).unwrap();

    let started = std::time::Instant::now();
    let mut connection = Connection::open(&path).unwrap();
    schema::migrate(&mut connection).unwrap();
    drop(connection);
    let upgrade = started.elapsed();
    assert_eq!(
        super::carry::rows(&path, &before),
        super::carry::rows(&before, &before)
    );
    let size = fs::metadata(&path).unwrap().len();

    for what in ["first", "second"] {
        let started = std::time::Instant::now();
        drop(VeloxDatabase::open(&path).unwrap());
        println!("{what} open: {} ms", started.elapsed().as_millis());
    }
    assert!(folder.set_aside().is_empty());
    println!(
        "upgraded {} MB in {} ms",
        size / 1_000_000,
        upgrade.as_millis()
    );
}
