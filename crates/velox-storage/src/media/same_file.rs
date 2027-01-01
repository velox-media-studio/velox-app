//! Tells when a file of a media server and a file of another source are one
//! file, seen two ways: by a shared folder and by the server on the same disk.
//!
//! Their sizes are equal, and so are their names where the server gives one.
//! Without a name the file must be large and the only one of its size.

use crate::StorageError;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

/// Smaller files of equal size are too often different files.
const MIN_SIZE_WITHOUT_NAME: u64 = 50_000_000;

const SERVER_KINDS: &str = "('jellyfin', 'emby')";

fn folded(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

fn base_name(locator: &str) -> &str {
    locator.rsplit('/').next().unwrap_or(locator)
}

/// Whether there is a media server to share a file with. Without one the
/// rules for the same file do not run, so a library of folders does no more
/// work than before.
pub(super) fn any_server(conn: &Connection) -> Result<bool, StorageError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM sources
                            WHERE kind IN {SERVER_KINDS} AND removed_at_epoch_sec IS NULL)"
        ))?
        .query_row([], |row| row.get(0))?)
}

/// Present files of one size, of media servers or of every other source.
fn of_size(
    conn: &Connection,
    size: u64,
    server: bool,
) -> Result<Vec<(u64, String, String)>, StorageError> {
    let not = if server { "" } else { "NOT" };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT f.id, f.locator, f.server_file_name
         FROM files f CROSS JOIN sources s ON s.id = f.source_id
         WHERE f.size_bytes = ?1 AND f.missing_since_epoch_sec IS NULL
           AND s.removed_at_epoch_sec IS NULL AND s.kind {not} IN {SERVER_KINDS}
         ORDER BY f.id"
    ))?;
    let rows = stmt.query_map(params![size as i64], |row| {
        Ok((row.get::<_, i64>(0)? as u64, row.get(1)?, row.get(2)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The files of other sources that are the server's file of this size and name.
pub(super) fn elsewhere(
    conn: &Connection,
    size: u64,
    server_name: &str,
) -> Result<Vec<u64>, StorageError> {
    if size == 0 {
        return Ok(Vec::new());
    }
    let mut found = of_size(conn, size, false)?;
    if !server_name.is_empty() {
        let wanted = folded(server_name);
        found.retain(|(_, locator, _)| folded(base_name(locator)) == wanted);
    } else if size < MIN_SIZE_WITHOUT_NAME || found.len() != 1 {
        found.clear();
    }
    Ok(found.into_iter().map(|(id, _, _)| id).collect())
}

/// The same files as these, across the line between servers and other sources.
fn counterparts(conn: &Connection, file_ids: &[u64]) -> Result<Vec<u64>, StorageError> {
    let mut found = Vec::new();
    if !any_server(conn)? {
        return Ok(found);
    }
    for file_id in file_ids {
        let file: Option<(bool, i64, String, String)> = conn
            .prepare_cached(&format!(
                "SELECT s.kind IN {SERVER_KINDS}, f.size_bytes, f.locator, f.server_file_name
                 FROM files f CROSS JOIN sources s ON s.id = f.source_id WHERE f.id = ?1"
            ))?
            .query_row(params![*file_id as i64], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .optional()?;
        let Some((server, size, locator, server_name)) = file else {
            continue;
        };
        let size = size.max(0) as u64;
        if server {
            found.extend(elsewhere(conn, size, &server_name)?);
            continue;
        }
        if size == 0 {
            continue;
        }
        let servers = of_size(conn, size, true)?;
        if servers.is_empty() {
            continue;
        }
        let mine = folded(base_name(&locator));
        let alone = size >= MIN_SIZE_WITHOUT_NAME && of_size(conn, size, false)?.len() == 1;
        found.extend(
            servers
                .into_iter()
                .filter(|(_, _, name)| {
                    if name.is_empty() {
                        alone
                    } else {
                        folded(name) == mine
                    }
                })
                .map(|(id, _, _)| id),
        );
    }
    Ok(found)
}

/// The film that already holds the same file.
pub(super) fn movie(conn: &Connection, file_ids: &[u64]) -> Result<Option<u64>, StorageError> {
    for file_id in counterparts(conn, file_ids)? {
        let found: Option<i64> = conn
            .prepare_cached("SELECT movie_id FROM movie_files WHERE file_id = ?1 LIMIT 1")?
            .query_row(params![file_id as i64], |row| row.get(0))
            .optional()?;
        if let Some(id) = found {
            return Ok(Some(id as u64));
        }
    }
    Ok(None)
}

/// The show that holds most of these files of other sources.
pub(super) fn show_holding(
    conn: &Connection,
    file_ids: &[u64],
) -> Result<Option<u64>, StorageError> {
    let mut count: HashMap<u64, usize> = HashMap::new();
    for file_id in file_ids {
        let show: Option<i64> = conn
            .prepare_cached(
                "SELECT e.show_id FROM episode_files l JOIN episodes e ON e.id = l.episode_id
                 WHERE l.file_id = ?1 LIMIT 1",
            )?
            .query_row(params![*file_id as i64], |row| row.get(0))
            .optional()?;
        if let Some(show) = show {
            *count.entry(show as u64).or_default() += 1;
        }
    }
    Ok(count
        .into_iter()
        .max_by_key(|(show, files)| (*files, std::cmp::Reverse(*show)))
        .map(|(show, _)| show))
}

/// The show that holds most of the same files as these.
pub(super) fn show(conn: &Connection, file_ids: &[u64]) -> Result<Option<u64>, StorageError> {
    show_holding(conn, &counterparts(conn, file_ids)?)
}

/// The episodes of a show that already hold the same file.
pub(crate) fn episodes(
    conn: &Connection,
    file_id: u64,
    show_id: u64,
) -> Result<Vec<u64>, StorageError> {
    for other in counterparts(conn, &[file_id])? {
        let mut stmt = conn.prepare_cached(
            "SELECT e.id FROM episode_files l JOIN episodes e ON e.id = l.episode_id
             WHERE l.file_id = ?1 AND e.show_id = ?2
             ORDER BY e.season_number, e.episode_number",
        )?;
        let ids = stmt
            .query_map(params![other as i64, show_id as i64], |row| {
                row.get::<_, i64>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if !ids.is_empty() {
            return Ok(ids.into_iter().map(|id| id as u64).collect());
        }
    }
    Ok(Vec::new())
}
