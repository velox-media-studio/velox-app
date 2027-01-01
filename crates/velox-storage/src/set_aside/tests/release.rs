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
";

fn pre_release(path: &Path) {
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
            (SELECT locator || ':' || duration_ms FROM files),
            (SELECT title FROM movies),
            (SELECT file_id || '>' || movie_id FROM movie_files),
            (SELECT position_ms || '/' || duration_ms FROM play_states),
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
fn a_released_database_is_opened_as_it_is() {
    let folder = Folder::new();
    let path = folder.database();
    drop(VeloxDatabase::open(&path).unwrap());
    Connection::open(&path)
        .unwrap()
        .execute_batch(ROWS)
        .unwrap();
    assert_eq!(
        number(&path, "PRAGMA application_id"),
        i64::from(schema::RELEASED_V1_FINGERPRINT)
    );
    let before = library(&path);

    drop(VeloxDatabase::open(&path).unwrap());

    assert!(folder.set_aside().is_empty());
    assert_eq!(library(&path), before);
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
        i64::from(schema::RELEASED_V1_FINGERPRINT)
    );
    // What the release added starts out filled.
    assert_eq!(number(&path, "SELECT count(DISTINCT uuid) FROM sources"), 2);
    assert_eq!(number(&path, "SELECT count(*) FROM sync_config"), 1);
}

#[test]
fn a_pre_release_library_is_carried_before_it_is_upgraded() {
    fn apply_v2(tx: &rusqlite::Transaction<'_>) -> Result<(), StorageError> {
        tx.execute_batch("ALTER TABLE sources ADD COLUMN probe TEXT NOT NULL DEFAULT 'v2'")?;
        Ok(())
    }
    let folder = Folder::new();
    let path = folder.database();
    pre_release(&path);
    let before = library(&path);

    set_aside_if_stale(&path).unwrap();
    assert_eq!(number(&path, "PRAGMA user_version"), 1);

    // Version 1 is there already, so only the later step runs.
    let mut connection = Connection::open(&path).unwrap();
    let steps = [schema::MigrationStep {
        version: 2,
        apply: apply_v2,
    }];
    schema::apply_migrations(&mut connection, &steps, 2).unwrap();
    drop(connection);

    assert_eq!(library(&path), before);
    assert_eq!(text(&path, "SELECT min(probe) FROM sources"), "v2");
    // An upgraded database is past replacing, whatever it was carried from.
    set_aside_if_stale(&path).unwrap();
    assert_eq!(folder.set_aside().len(), 1);
    assert_eq!(number(&path, "PRAGMA user_version"), 2);
}
