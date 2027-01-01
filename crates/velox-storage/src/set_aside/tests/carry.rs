use super::*;
use rusqlite::types::Value;
use std::collections::BTreeMap;
use std::process::Command;
use std::time::Instant;

/// Rows in every part of a library. Uses no column that an old schema of these
/// tests leaves out.
const LIBRARY: &str = "
    INSERT INTO sources (kind, name, address, created_at_epoch_sec)
        VALUES ('webdav', 'One', 'a', 1), ('webdav', 'Two', 'b', 1), ('webdav', 'Gone', 'c', 1);
    DELETE FROM sources WHERE id = 3;
    INSERT INTO files (source_id, locator, duration_ms, width, first_seen_at_epoch_sec,
                       probed, in_library)
        VALUES (1, 'Films/a.mkv', 1000, 1920, 1, 1, 1),
               (1, 'Shows/b.mkv', 2000, 1280, 1, 2, 1),
               (2, 'c.mkv', NULL, NULL, 1, 0, 1);
    INSERT INTO file_tracks (file_id, kind, ordering, stream_index) VALUES (1, 'audio', 0, 1);
    INSERT INTO file_bars VALUES (1, 0.13, 0.13, 0, 0, 0, 142, 1920, 796);
    INSERT INTO movies (title, sort_title, added_at_epoch_sec) VALUES ('A', 'a', 1);
    INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec) VALUES (1, 1, 1);
    INSERT INTO shows (title, sort_title, added_at_epoch_sec) VALUES ('B', 'b', 1);
    INSERT INTO seasons (show_id, season_number) VALUES (1, 1);
    INSERT INTO episodes (show_id, season_id, season_number, episode_number, title,
                          added_at_epoch_sec)
        VALUES (1, 1, 1, 1, 'First', 1);
    INSERT INTO episode_files (file_id, episode_id) VALUES (2, 1);
    INSERT INTO play_states (file_id, position_ms, duration_ms, last_played_at_epoch_sec,
                             updated_at_epoch_sec)
        VALUES (1, 500, 1000, 5, 5), (2, 1900, 2000, 6, 6);
    INSERT INTO settings (key, value, updated_at_epoch_sec) VALUES ('k', 'v', 1);
    INSERT INTO pinned_folders (source_id, path) VALUES (1, 'Films');
    UPDATE play_states SET watched = 1 WHERE file_id = 2;
    UPDATE movies SET match_status = 'manual';
    INSERT INTO people (name, name_search) VALUES ('P', 'p');
    INSERT INTO credits (media_type, media_id, person_id) VALUES ('movie', 1, 1);
    INSERT INTO search_entries (source_id, folder, name, is_dir, file_id, depth, sort_key,
                                search_text, search_pinyin)
        VALUES (1, 'Films', 'a.mkv', 0, 1, 1, 'a', 'a', 'a');
    UPDATE library_revision SET revision = 41;
";

/// What makes the database of an earlier build differ from a current one.
const EARLIER: [(&str, &str); 9] = [
    ("a column was added", "ALTER TABLE files DROP COLUMN etag"),
    ("a table was added", "DROP TABLE tmdb_show_cache"),
    (
        "a column was removed",
        "ALTER TABLE files ADD COLUMN gone TEXT DEFAULT 'x'",
    ),
    (
        "a table was removed",
        "CREATE TABLE gone (id INTEGER PRIMARY KEY AUTOINCREMENT, x TEXT);
         INSERT INTO gone (x) VALUES ('x')",
    ),
    (
        "a trigger changed",
        "DROP TRIGGER trg_movie_files_link;
         CREATE TRIGGER trg_movie_files_link AFTER INSERT ON movie_files
         BEGIN UPDATE files SET linked = 1 WHERE id = NEW.file_id; SELECT 1; END",
    ),
    (
        "an index changed",
        "DROP INDEX idx_movies_year;
         CREATE INDEX idx_movies_year ON movies(year)",
    ),
    (
        "a constraint changed",
        "DROP TABLE settings;
         CREATE TABLE settings (key TEXT, value TEXT, updated_at_epoch_sec INTEGER)",
    ),
    (
        "the first rows are in a new table",
        "DROP TABLE library_revision",
    ),
    EARLIER_VERSION_2,
];

/// Version 2 before server files kept their names.
const EARLIER_VERSION_2: (&str, &str) = (
    "an earlier version 2",
    "DROP INDEX idx_files_size;
     ALTER TABLE files DROP COLUMN server_file_name",
);

/// A database of an earlier build: a current one, changed, then filled.
fn earlier(path: &Path, change: &str, rows: &str) {
    drop(VeloxDatabase::open(path).unwrap());
    let connection = Connection::open(path).unwrap();
    connection
        .execute_batch("PRAGMA foreign_keys = OFF")
        .unwrap();
    connection.execute_batch(change).unwrap();
    connection
        .execute_batch("PRAGMA foreign_keys = ON")
        .unwrap();
    let rows = if change == "DROP TABLE library_revision" {
        rows.replace("UPDATE library_revision SET revision = 41;", "")
    } else {
        rows.to_string()
    };
    connection.execute_batch(&rows).unwrap();
    connection
        .pragma_update(
            None,
            "application_id",
            schema::RELEASED_V1_FINGERPRINT.wrapping_add(1),
        )
        .unwrap();
}

fn query(connection: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut statement = connection.prepare(sql).unwrap();
    let width = statement.column_count();
    statement
        .query_map([], |row| (0..width).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn number(path: &Path, sql: &str) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

fn names(connection: &Connection, sql: &str) -> Vec<String> {
    query(connection, sql)
        .into_iter()
        .map(|mut row| match row.remove(0) {
            Value::Text(name) => name,
            other => panic!("{other:?}"),
        })
        .collect()
}

const TABLES: &str = "SELECT name FROM sqlite_master WHERE type = 'table'";

/// Everything the schema of a database consists of.
fn shape(path: &Path) -> Vec<Vec<Value>> {
    let connection = Connection::open(path).unwrap();
    let mut shape = query(
        &connection,
        "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name",
    );
    let mut tables = names(&connection, TABLES);
    tables.sort();
    for table in tables {
        shape.push(vec![Value::Text(table.clone())]);
        shape.extend(query(
            &connection,
            &format!("SELECT * FROM pragma_table_xinfo('{table}')"),
        ));
    }
    shape
}

/// The rows of every table, limited to the columns `like` also has. `probed` is
/// left out; it has tests of its own.
pub(super) fn rows(path: &Path, like: &Path) -> BTreeMap<String, Vec<String>> {
    let connection = Connection::open(path).unwrap();
    let other = Connection::open(like).unwrap();
    let mut all = BTreeMap::new();
    for table in names(&other, TABLES) {
        let columns = |connection: &Connection| {
            names(
                connection,
                &format!("SELECT name FROM pragma_table_info('{table}')"),
            )
        };
        let theirs = columns(&other);
        let shared: Vec<String> = columns(&connection)
            .into_iter()
            .filter(|column| theirs.contains(column) && column != "probed")
            .collect();
        if shared.is_empty() {
            continue;
        }
        let mut sql = format!("SELECT {} FROM {table}", shared.join(", "));
        // Copying no rows records a zero, which means the same as no record,
        // and the numbers of a removed table are not needed.
        if table == "sqlite_sequence" {
            let tables = names(&other, TABLES).join("', '");
            sql.push_str(&format!(" WHERE seq != 0 AND name IN ('{tables}')"));
        }
        let mut found: Vec<String> = query(&connection, &sql)
            .iter()
            .map(|row| format!("{row:?}"))
            .collect();
        found.sort();
        all.insert(table, found);
    }
    all
}

fn assert_no_leftovers(folder: &Folder) {
    for suffix in [".carrying", ".carrying-journal", ".keeping"] {
        let file = with_suffix(&folder.database(), suffix);
        assert!(!file.exists(), "{}", file.display());
    }
}

#[test]
fn rows_are_carried_into_a_database_like_a_new_one() {
    for (what, change) in EARLIER {
        let folder = Folder::new();
        let path = folder.database();
        earlier(&path, change, LIBRARY);
        let before = folder.0.join("before.sqlite");
        fs::copy(&path, &before).unwrap();
        let fresh = folder.0.join("fresh.sqlite");
        drop(VeloxDatabase::open(&fresh).unwrap());

        set_aside_if_stale(&path).unwrap();

        assert_eq!(shape(&path), shape(&fresh), "{what}");
        let expected = rows(&before, &path);
        assert_eq!(rows(&path, &before), expected, "{what}");
        if change == "DROP TABLE library_revision" {
            assert_eq!(number(&path, "SELECT revision FROM library_revision"), 0);
        }
        assert!(expected["sources"].len() == 2 && expected["play_states"].len() == 2);
        assert_eq!(
            number(&path, "PRAGMA application_id"),
            i64::from(schema::UNRELEASED_V2_FINGERPRINT)
        );
        let kept = folder.set_aside();
        assert_eq!(kept.len(), 1, "{what}: {kept:?}");
        assert_eq!(
            rows(&folder.0.join(&kept[0]), &before),
            rows(&before, &before)
        );
        assert_no_leftovers(&folder);
        VeloxDatabase::open(&path).unwrap();
        assert_eq!(folder.set_aside().len(), 1, "{what}");
    }
}

#[test]
fn numbers_already_given_out_are_not_given_out_again() {
    let folder = Folder::new();
    earlier(&folder.database(), EARLIER[0].1, LIBRARY);
    set_aside_if_stale(&folder.database()).unwrap();
    let connection = Connection::open(folder.database()).unwrap();
    connection
        .execute_batch(
            "INSERT INTO sources (kind, name, address, created_at_epoch_sec)
             VALUES ('webdav', 'Next', 'd', 1)",
        )
        .unwrap();
    assert_eq!(connection.last_insert_rowid(), 4);
}

#[test]
fn headers_are_read_again_only_when_files_gained_a_column() {
    for (change, expected) in [(EARLIER[0].1, [0, 2, 0]), (EARLIER[1].1, [1, 2, 0])] {
        let folder = Folder::new();
        earlier(&folder.database(), change, LIBRARY);
        set_aside_if_stale(&folder.database()).unwrap();
        let connection = Connection::open(folder.database()).unwrap();
        let found = query(
            &connection,
            "SELECT probed, duration_ms FROM files ORDER BY id",
        );
        let probed: Vec<Value> = found.iter().map(|row| row[0].clone()).collect();
        assert_eq!(probed, expected.map(Value::Integer), "{change}");
        assert_eq!(found[0][1], Value::Integer(1000));
    }
}

#[test]
fn rows_that_cannot_be_carried_leave_an_empty_database() {
    let cases = [
        (
            "a new column must have a value and has no default",
            "DROP TABLE settings; CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)",
            "INSERT INTO settings VALUES ('k', 'v')",
        ),
        (
            "a row breaks a new constraint",
            "DROP TABLE settings;
             CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT,
                                    updated_at_epoch_sec INTEGER)",
            "INSERT INTO settings VALUES ('k', NULL, 1)",
        ),
        (
            "a row refers to nothing",
            "",
            "PRAGMA foreign_keys = OFF;
             INSERT INTO movie_genres (movie_id, genre) VALUES (99, 'x')",
        ),
    ];
    for (what, change, rows_added) in cases {
        let folder = Folder::new();
        let path = folder.database();
        let library = if change.is_empty() {
            format!("{LIBRARY}{rows_added}")
        } else {
            let start = "INSERT INTO settings (key, value, updated_at_epoch_sec) \
                         VALUES ('k', 'v', 1);";
            assert!(LIBRARY.contains(start));
            LIBRARY.replace(start, &format!("{rows_added};"))
        };
        earlier(&path, change, &library);
        let before = folder.0.join("before.sqlite");
        fs::copy(&path, &before).unwrap();

        set_aside_if_stale(&path).unwrap();
        assert!(!path.exists(), "{what}");
        VeloxDatabase::open(&path).unwrap();

        assert_eq!(number(&path, "SELECT count(*) FROM sources"), 0, "{what}");
        let kept = folder.set_aside();
        assert_eq!(kept.len(), 1, "{what}: {kept:?}");
        assert_eq!(
            rows(&folder.0.join(&kept[0]), &before),
            rows(&before, &before)
        );
        assert_no_leftovers(&folder);
    }
}

/// Rebuilding such a table is not written yet; add it with the first one.
#[test]
fn the_schema_has_no_virtual_tables() {
    let mut connection = Connection::open_in_memory().unwrap();
    schema::migrate(&mut connection).unwrap();
    let found = names(
        &connection,
        "SELECT name FROM sqlite_master WHERE sql LIKE 'CREATE VIRTUAL%'",
    );
    assert!(found.is_empty(), "{found:?}");
}

/// Run by [`an_app_stopped_at_any_step_loses_nothing`] in a process of its own.
#[test]
#[ignore = "stops the process"]
fn stops_midway() {
    let path = std::env::var_os("VELOX_CARRY_DATABASE").unwrap();
    set_aside_if_stale(Path::new(&path)).unwrap();
}

/// Makes one kind of old database at a path.
type Build = fn(&Path);

#[test]
fn an_app_stopped_at_any_step_loses_nothing() {
    let steps = [
        "locked", "tables", "copying", "copied", "built", "keeping", "kept", "replaced",
    ];
    // Each kind of old database, and what carrying alone makes it.
    let kinds: [(&str, Build, i32); 3] = [
        (
            "development version 2",
            |path| earlier(path, EARLIER[0].1, LIBRARY),
            schema::UNRELEASED_V2_FINGERPRINT,
        ),
        (
            "earlier version 2",
            |path| earlier(path, EARLIER_VERSION_2.1, LIBRARY),
            schema::UNRELEASED_V2_FINGERPRINT,
        ),
        (
            "development version 1",
            super::release::pre_release,
            schema::RELEASED_V1_FINGERPRINT,
        ),
    ];
    for (kind, build, carried) in kinds {
        for step in steps {
            let folder = Folder::new();
            let path = folder.database();
            build(&path);
            let before = folder.0.join("before.sqlite");
            fs::copy(&path, &before).unwrap();

            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "set_aside::tests::carry::stops_midway"])
                .arg("--ignored")
                .env("VELOX_STOP_CARRYING", step)
                .env("VELOX_CARRY_DATABASE", &path)
                .output()
                .unwrap()
                .status;
            assert_eq!(status.code(), Some(86), "{kind}, {step}");

            // The name holds a whole database, the old or the new one.
            let current = number(&path, "PRAGMA application_id") == i64::from(carried);
            assert_eq!(current, step == "replaced", "{kind}, {step}");
            assert_eq!(rows(&path, &before), rows(&before, &path), "{kind}, {step}");

            drop(VeloxDatabase::open(&path).unwrap());
            assert_eq!(
                number(&path, "PRAGMA application_id"),
                i64::from(schema::UNRELEASED_V2_FINGERPRINT)
            );
            for table in ["sources", "pinned_folders", "play_states"] {
                let sql = format!("SELECT count(*) FROM {table}");
                assert_eq!(
                    number(&path, &sql),
                    number(&before, &sql),
                    "{kind}, {step}: {table}"
                );
            }
            assert_no_leftovers(&folder);
        }
    }
}

/// 10,000 movies and 9,000 episodes, with what a scan and matching store.
pub(super) const LARGE: &str = "
    INSERT INTO sources (kind, name, address, created_at_epoch_sec)
        VALUES ('webdav', 'One', 'a', 1);
    CREATE TEMP TABLE n AS WITH RECURSIVE c(i) AS
        (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < 19000) SELECT i FROM c;
    INSERT INTO files (source_id, locator, folder, size_bytes, duration_ms,
                       first_seen_at_epoch_sec, probed, in_library)
        SELECT 1, printf('Videos/folder %d/file %d.mkv', i, i), printf('Videos/folder %d', i),
               4000000000, 5400000, i, 1, 1 FROM n;
    INSERT INTO file_tracks (file_id, kind, ordering, stream_index, language, codec)
        SELECT n.i, 'audio', k.i, k.i, 'eng', 'aac' FROM n, n AS k WHERE k.i <= 4;
    INSERT INTO movies (title, sort_title, year, overview, added_at_epoch_sec)
        SELECT printf('Movie %d', i), printf('movie %d', i), 2000,
               hex(zeroblob(200)), i FROM n WHERE i <= 10000;
    INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec)
        SELECT i, i, i FROM n WHERE i <= 10000;
    INSERT INTO shows (title, sort_title, added_at_epoch_sec)
        SELECT printf('Show %d', i), printf('show %d', i), i FROM n WHERE i <= 450;
    INSERT INTO seasons (show_id, season_number) SELECT i, 1 FROM n WHERE i <= 450;
    INSERT INTO episodes (show_id, season_id, season_number, episode_number, title, overview,
                          added_at_epoch_sec)
        SELECT (i - 1) / 20 + 1, (i - 1) / 20 + 1, 1, (i - 1) % 20 + 1, printf('Episode %d', i),
               hex(zeroblob(200)), i FROM n WHERE i <= 9000;
    INSERT INTO episode_files (file_id, episode_id) SELECT i + 10000, i FROM n WHERE i <= 9000;
    INSERT INTO people (name, name_search)
        SELECT printf('Person %d', i), printf('person %d', i) FROM n;
    INSERT INTO credits (media_type, media_id, person_id, ordering)
        SELECT 'movie', n.i, (n.i + k.i * 7) % 19000 + 1, k.i
        FROM n, n AS k WHERE n.i <= 10000 AND k.i <= 12;
    INSERT INTO images (owner_type, owner_id, kind, remote_url, last_used_at_epoch_sec,
                        created_at_epoch_sec)
        SELECT 'movie', n.i, printf('kind %d', k.i), printf('https://images.invalid/%d.jpg', n.i),
               1, 1 FROM n, n AS k WHERE n.i <= 10000 AND k.i <= 2;
    INSERT INTO play_states (file_id, position_ms, duration_ms, updated_at_epoch_sec)
        SELECT i, 1000, 5400000, i FROM n WHERE i % 5 = 0;
";

#[test]
#[ignore = "a timing, run with --release --nocapture"]
fn carrying_a_large_library() {
    let folder = Folder::new();
    let path = folder.database();
    earlier(&path, EARLIER[0].1, LARGE);
    // Opening once computes the search keys, as using the library would have.
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "application_id", schema::UNRELEASED_V2_FINGERPRINT)
        .unwrap();
    drop(VeloxDatabase::open(&path).unwrap());
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "application_id", 1)
        .unwrap();
    let size = fs::metadata(&path).unwrap().len();

    let started = Instant::now();
    set_aside_if_stale(&path).unwrap();
    let taken = started.elapsed();

    assert_eq!(number(&path, "SELECT count(*) FROM files"), 19000);
    let entries = number(&path, "SELECT count(*) FROM search_entries");
    println!(
        "carried {} MB ({entries} search entries) in {} ms",
        size / 1_000_000,
        taken.as_millis()
    );
}
