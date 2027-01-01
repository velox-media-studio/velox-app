//! Carries the library of a pre-release database into a new one of its version.
//!
//! The new database is built beside the old one and takes its name only once it
//! is complete and checked. The old one is copied, not moved, to the name it is
//! kept under, so the database name always holds one of the two, whole, however
//! the app is stopped.

use super::with_suffix;
use crate::{schema, StorageError};
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection};
use std::fs;
use std::path::Path;

/// The new database while it is being built.
const BUILDING: &str = ".carrying";
/// The copy of the old one while it is being made.
const KEEPING: &str = ".keeping";
const UNFINISHED: [&str; 3] = [".carrying", ".carrying-journal", ".keeping"];

/// The statements of one schema object, as SQLite stores them.
struct Object {
    kind: String,
    name: String,
    sql: String,
}

/// Replaces the stale database at `path`, held by `lock`, with a new one that
/// has its rows, and keeps the old one as `kept`. On an error the database at
/// `path` is still the old one.
pub(super) fn carry(path: &Path, lock: Connection, kept: &Path) -> Result<(), String> {
    remove_unfinished(path);
    reached("locked");
    let building = with_suffix(path, BUILDING);
    let version: i64 = lock
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(text)?;
    let reference = reference(version).map_err(text)?;
    let objects = objects(&reference).map_err(text)?;
    // Such a table has to be rebuilt its own way, not copied.
    if let Some(object) = objects.iter().find(|o| is_virtual(&o.sql)) {
        return Err(format!("{} is a virtual table", object.name));
    }

    create_tables(&building, &objects).map_err(text)?;
    reached("tables");
    let copied = copy_rows(&lock, &building, &objects)?;
    reached("copied");
    finish(&building, &reference, &objects, &copied)?;
    sync(&building)?;
    reached("built");

    // Leaves the old database as one file, with nothing beside it that could be
    // taken for a part of the new one.
    let mode: String = lock
        .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if mode != "delete" {
        return Err("the write-ahead log could not be removed".into());
    }
    lock.close().map_err(|(_, error)| error.to_string())?;
    let _ = fs::remove_file(with_suffix(path, "-shm"));

    let keeping = with_suffix(path, KEEPING);
    fs::copy(path, &keeping).map_err(|error| error.to_string())?;
    sync(&keeping)?;
    reached("keeping");
    fs::rename(&keeping, kept).map_err(|error| error.to_string())?;
    reached("kept");
    fs::rename(&building, path).map_err(|error| error.to_string())?;
    reached("replaced");
    Ok(())
}

/// Deletes what an attempt that did not finish left behind.
pub(super) fn remove_unfinished(path: &Path) {
    for suffix in UNFINISHED {
        if let Err(error) = fs::remove_file(with_suffix(path, suffix)) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "could not delete an unfinished database");
            }
        }
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn sync(path: &Path) -> Result<(), String> {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())
}

/// An empty database built the way a new library is.
fn reference(version: i64) -> Result<Connection, StorageError> {
    let mut connection = Connection::open_in_memory()?;
    if version == 1 {
        schema::migrate_to_v1(&mut connection)?;
    } else {
        schema::migrate(&mut connection)?;
    }
    Ok(connection)
}

/// Everything the schema creates, in the order it was created. SQLite's own
/// tables and indexes come with the statements and are left out.
fn objects(reference: &Connection) -> Result<Vec<Object>, StorageError> {
    let mut statement = reference.prepare(
        "SELECT type, name, sql FROM sqlite_master
         WHERE sql IS NOT NULL AND substr(name, 1, 7) != 'sqlite_'
         ORDER BY rowid",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(Object {
            kind: row.get(0)?,
            name: row.get(1)?,
            sql: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn is_virtual(sql: &str) -> bool {
    sql.to_ascii_uppercase().starts_with("CREATE VIRTUAL")
}

fn create_tables(building: &Path, objects: &[Object]) -> Result<(), StorageError> {
    let mut connection = Connection::open(building)?;
    let transaction = connection.transaction()?;
    for object in objects.iter().filter(|object| object.kind == "table") {
        transaction.execute_batch(&object.sql)?;
    }
    transaction.commit()?;
    Ok(())
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The columns of a table and whether each is generated; none if the table is
/// not there.
fn columns(
    connection: &Connection,
    database: &str,
    table: &str,
) -> Result<Vec<(String, bool)>, StorageError> {
    let mut statement =
        connection.prepare("SELECT name, hidden != 0 FROM pragma_table_xinfo(?1, ?2)")?;
    let rows = statement.query_map([table, database], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn has_column(columns: &[(String, bool)], name: &str) -> bool {
    columns
        .iter()
        .any(|(column, _)| column.eq_ignore_ascii_case(name))
}

fn has_table(connection: &Connection, table: &str) -> Result<bool, StorageError> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM main.sqlite_master
                        WHERE type = 'table' AND name = ?1 COLLATE NOCASE)",
        [table],
        |row| row.get(0),
    )?)
}

fn count(connection: &Connection, table: &str) -> Result<i64, StorageError> {
    let sql = format!("SELECT count(*) FROM {table}");
    Ok(connection.query_row(&sql, [], |row| row.get(0))?)
}

/// What [`copy_rows`] found out about the old database.
struct Copied {
    /// Tables of the new schema that the old database does not have.
    added_tables: Vec<String>,
    files_gained_columns: bool,
}

/// Copies every column both databases have. Runs before there are indexes,
/// triggers and views, so that rows arrive exactly as they were.
fn copy_rows(lock: &Connection, building: &Path, objects: &[Object]) -> Result<Copied, String> {
    let building = building.to_str().ok_or("the path is not valid text")?;
    // Rows come in one table at a time; references are checked at the end.
    lock.execute_batch("PRAGMA foreign_keys = OFF")
        .map_err(text)?;
    lock.execute("ATTACH DATABASE ?1 AS carried", [building])
        .map_err(text)?;
    lock.execute_batch("BEGIN").map_err(text)?;
    let mut copied = Copied {
        added_tables: Vec::new(),
        files_gained_columns: false,
    };
    for object in objects.iter().filter(|object| object.kind == "table") {
        let name = object.name.as_str();
        if !has_table(lock, name).map_err(text)? {
            copied.added_tables.push(name.to_string());
            continue;
        }
        let old = columns(lock, "main", name).map_err(text)?;
        let new = columns(lock, "carried", name).map_err(text)?;
        if name == "files" {
            copied.files_gained_columns = new.iter().any(|(c, _)| !has_column(&old, c));
        }
        let shared = new
            .iter()
            .filter(|(column, generated)| !generated && has_column(&old, column))
            .map(|(column, _)| quote(column))
            .collect::<Vec<_>>()
            .join(", ");
        let table = quote(name);
        if !shared.is_empty() {
            lock.execute_batch(&format!(
                "INSERT INTO carried.{table} ({shared}) SELECT {shared} FROM main.{table}"
            ))
            .map_err(|error| format!("{name}: {error}"))?;
        }
        // A conflict clause in a constraint can drop rows without an error.
        let before = count(lock, &format!("main.{table}")).map_err(text)?;
        let after = count(lock, &format!("carried.{table}")).map_err(text)?;
        if before != after {
            return Err(format!("{name}: {after} of {before} rows were copied"));
        }
    }
    copy_sequences(lock).map_err(text)?;
    reached("copying");
    lock.execute_batch("COMMIT; DETACH DATABASE carried")
        .map_err(text)?;
    Ok(copied)
}

/// Keeps the numbers already given out from being given out again.
fn copy_sequences(lock: &Connection) -> Result<(), StorageError> {
    let in_both: bool = lock.query_row(
        "SELECT EXISTS (SELECT 1 FROM main.sqlite_master WHERE name = 'sqlite_sequence')
            AND EXISTS (SELECT 1 FROM carried.sqlite_master WHERE name = 'sqlite_sequence')",
        [],
        |row| row.get(0),
    )?;
    if in_both {
        lock.execute_batch(
            "DELETE FROM carried.sqlite_sequence
                 WHERE name IN (SELECT name FROM main.sqlite_sequence);
             INSERT INTO carried.sqlite_sequence (name, seq)
                 SELECT name, seq FROM main.sqlite_sequence
                 WHERE name IN (SELECT name FROM carried.sqlite_master WHERE type = 'table');",
        )?;
    }
    Ok(())
}

/// Adds the rows a new database starts with to tables the old one did not have.
fn add_first_rows(
    reference: &Connection,
    connection: &Connection,
    table: &str,
) -> Result<(), StorageError> {
    let table = quote(table);
    let mut select = reference.prepare(&format!("SELECT * FROM {table}"))?;
    let width = select.column_count();
    let marks = vec!["?"; width].join(", ");
    let mut insert = connection.prepare(&format!("INSERT INTO {table} VALUES ({marks})"))?;
    let mut rows = select.query([])?;
    while let Some(row) = rows.next()? {
        let values = (0..width)
            .map(|index| row.get::<_, Value>(index))
            .collect::<Result<Vec<_>, _>>()?;
        insert.execute(params_from_iter(values))?;
    }
    Ok(())
}

/// Adds indexes, views and triggers to the copied rows, marks the database as
/// current and checks it.
fn finish(
    building: &Path,
    reference: &Connection,
    objects: &[Object],
    copied: &Copied,
) -> Result<(), String> {
    let mut connection = Connection::open(building).map_err(text)?;
    let transaction = connection.transaction().map_err(text)?;
    for table in &copied.added_tables {
        add_first_rows(reference, &transaction, table).map_err(text)?;
    }
    // Headers are read again, in the background, for what the new columns hold.
    // The values read before stay until then.
    if copied.files_gained_columns {
        transaction
            .execute("UPDATE files SET probed = 0 WHERE probed = 1", [])
            .map_err(text)?;
    }
    for kind in ["index", "view", "trigger"] {
        for object in objects.iter().filter(|object| object.kind == kind) {
            transaction
                .execute_batch(&object.sql)
                .map_err(|error| format!("{}: {error}", object.name))?;
        }
    }
    for pragma in ["user_version", "application_id"] {
        let value: i64 = reference
            .query_row(&format!("PRAGMA {pragma}"), [], |row| row.get(0))
            .map_err(text)?;
        transaction
            .pragma_update(None, pragma, value)
            .map_err(text)?;
    }
    transaction.commit().map_err(text)?;

    let dangling = connection
        .prepare("PRAGMA foreign_key_check")
        .and_then(|mut statement| statement.exists([]))
        .map_err(text)?;
    if dangling {
        return Err("a row refers to one that does not exist".into());
    }
    let state: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(text)?;
    if state != "ok" {
        return Err(format!("integrity check: {state}"));
    }
    connection.close().map_err(|(_, error)| error.to_string())
}

/// Lets a test stop the process between two steps, as a killed app would.
fn reached(_step: &str) {
    #[cfg(test)]
    if std::env::var("VELOX_STOP_CARRYING").is_ok_and(|at| at == _step) {
        std::process::exit(86);
    }
}
