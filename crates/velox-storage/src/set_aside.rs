//! Replaces a database made by a build from before the first release.
//!
//! Its rows are carried into a new database. If that is not possible, a new
//! empty one is created. Either way the old database is renamed and kept.

mod carry;

use crate::{schema, StorageError};
use rusqlite::{Connection, OpenFlags};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Marks the files this module renamed; only those are ever deleted.
const MARK: &str = ".set-aside-";
const KEPT: usize = 2;
const SIDE_FILES: [&str; 3] = ["", "-wal", "-shm"];

/// Replaces the database at `path` when it was built by an earlier development
/// build: version 1 not from the released statements, or version 2 not from the
/// current ones. A released database, and one at any later version, is left
/// alone.
pub(crate) fn set_aside_if_stale(path: &Path) -> Result<(), StorageError> {
    if !path.is_file() || !is_stale(&connect(path)?)? {
        return Ok(());
    }
    let replaced = replace(path).map_err(|error| {
        StorageError::InvalidState(format!(
            "cannot set aside the pre-release database: {error}"
        ))
    })?;
    if let Some((kept, carried)) = replaced {
        if carried {
            tracing::info!(
                kept = %kept.display(),
                "the database schema changed; the library was carried into a new database"
            );
        } else {
            tracing::warn!(
                kept = %kept.display(),
                "the database schema changed; the old database was renamed and a new one is created"
            );
        }
        remove_older(path);
    }
    Ok(())
}

/// Returns the name the old database is kept under and whether its rows were
/// carried over, or `None` if it was replaced meanwhile.
fn replace(path: &Path) -> Result<Option<(PathBuf, bool)>, String> {
    let Some(lock) = lock_stale(path)? else {
        return Ok(None);
    };
    let kept = free_name(path, &lock)?;
    match carry::carry(path, lock, &kept) {
        Ok(()) => Ok(Some((kept, true))),
        Err(error) => {
            tracing::warn!(%error, "the library could not be carried over");
            carry::remove_unfinished(path);
            Ok(move_away(path)?.map(|kept| (kept, false)))
        }
    }
}

fn connect(path: &Path) -> Result<Connection, StorageError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(Duration::from_secs(1))?;
    Ok(connection)
}

fn is_stale(connection: &Connection) -> Result<bool, StorageError> {
    let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let built: i32 = connection.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    Ok((version == 1 && built != schema::RELEASED_V1_FINGERPRINT)
        || (version == 2 && built != schema::UNRELEASED_V2_FINGERPRINT))
}

/// Takes the database for this process alone, or returns `None` if it is no
/// longer stale.
fn lock_stale(path: &Path) -> Result<Option<Connection>, String> {
    let text = |error: rusqlite::Error| error.to_string();
    let lock = connect(path).map_err(|error| error.to_string())?;
    // In this mode the first access fails while anyone else has the file open.
    lock.query_row("PRAGMA locking_mode = EXCLUSIVE", [], |_| Ok(()))
        .map_err(text)?;
    lock.execute_batch("BEGIN EXCLUSIVE; COMMIT;")
        .map_err(text)?;
    if !is_stale(&lock).map_err(|error| error.to_string())? {
        return Ok(None);
    }
    // Everything goes into the main file first, so that an interrupted rename
    // cannot separate data from it.
    lock.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .map_err(text)?;
    Ok(Some(lock))
}

/// A name for the old database that nothing has yet.
fn free_name(path: &Path, connection: &Connection) -> Result<PathBuf, String> {
    let stamp: String = connection
        .query_row("SELECT strftime('%Y%m%d-%H%M%f', 'now')", [], |row| {
            row.get(0)
        })
        .map_err(|error| error.to_string())?;
    let mut target = with_suffix(path, &format!("{MARK}{stamp}"));
    let mut number = 1;
    while target.exists() {
        number += 1;
        target = with_suffix(path, &format!("{MARK}{stamp}-{number}"));
    }
    Ok(target)
}

/// Renames the database without carrying anything over. Returns the new name,
/// or `None` if the database was replaced meanwhile.
fn move_away(path: &Path) -> Result<Option<PathBuf>, String> {
    let Some(lock) = lock_stale(path)? else {
        return Ok(None);
    };
    let target = free_name(path, &lock)?;
    rename_all(path, &target).map_err(|error| error.to_string())?;
    Ok(Some(target))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

/// Renames the database and its side files, or none of them.
fn rename_all(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut moved = Vec::new();
    for suffix in SIDE_FILES {
        let source = with_suffix(from, suffix);
        if !source.exists() {
            continue;
        }
        let target = with_suffix(to, suffix);
        if let Err(error) = fs::rename(&source, &target) {
            for (source, target) in moved {
                let _ = fs::rename(target, source);
            }
            return Err(error);
        }
        moved.push((source, target));
    }
    Ok(())
}

/// Whether `rest` is what follows [`MARK`] in a name given by [`free_name`].
fn is_stamp(rest: &str) -> bool {
    let shape = "00000000-000000.000";
    rest.len() >= shape.len()
        && rest.bytes().zip(shape.bytes()).all(|(byte, expected)| {
            if expected == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == expected
            }
        })
        && rest.get(shape.len()..).is_some_and(|number| {
            number.is_empty()
                || number
                    .strip_prefix('-')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Deletes all but the newest databases set aside earlier.
fn remove_older(path: &Path) {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let prefix = format!("{name}{MARK}");
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    let mut old: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|entry| entry.strip_prefix(&prefix).is_some_and(is_stamp))
        .collect();
    old.sort();
    old.reverse();
    for entry in old.into_iter().skip(KEPT) {
        for suffix in SIDE_FILES {
            let file = with_suffix(&parent.join(&entry), suffix);
            if let Err(error) = fs::remove_file(&file) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(%error, "could not delete an old database");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
