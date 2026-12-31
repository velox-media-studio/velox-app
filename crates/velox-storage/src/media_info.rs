//! Which files still need their headers read, and saving what was read.

use rusqlite::{params, OptionalExtension};
use velox_model::library::FileProbe;

use crate::sources::apply_probe_on;
use crate::tracks::validate_tracks;
use crate::util::bump_revision;
use crate::{StorageError, VeloxDatabase};

/// A file whose header has not been read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInfoTarget {
    pub file_id: u64,
    pub source_id: u64,
    pub locator: String,
    pub size_bytes: u64,
    pub modified_at_epoch_sec: Option<i64>,
    /// Whether the file belongs to a movie or an episode.
    pub linked: bool,
}

/// What reading one file came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInfoResult {
    pub file_id: u64,
    /// The size and time the file had when the read started. The result is
    /// dropped if the record says otherwise by now.
    pub size_bytes: u64,
    pub modified_at_epoch_sec: Option<i64>,
    /// `None` when the file cannot be read, so that it is not tried again
    /// until it changes.
    pub probe: Option<FileProbe>,
}

const TARGET_COLUMNS: &str =
    "id, source_id, locator, size_bytes, modified_at_epoch_sec, linked FROM files";

/// The conditions repeat the ones of `idx_files_media_info`, in the order the
/// index is sorted, so that nothing is scanned or sorted to find the next file.
pub(crate) fn candidates_sql() -> String {
    format!(
        "SELECT {TARGET_COLUMNS}
         WHERE source_id = ?1 AND probed = 0 AND in_library != 0
           AND missing_since_epoch_sec IS NULL AND match_state != 'ignored'
           AND EXISTS (SELECT 1 FROM sources s
                       WHERE s.id = ?1 AND s.removed_at_epoch_sec IS NULL)
         ORDER BY linked DESC, first_seen_at_epoch_sec DESC, id DESC
         LIMIT ?2"
    )
}

fn target_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaInfoTarget> {
    Ok(MediaInfoTarget {
        file_id: row.get::<_, i64>(0)? as u64,
        source_id: row.get::<_, i64>(1)? as u64,
        locator: row.get(2)?,
        size_bytes: row.get::<_, i64>(3)?.max(0) as u64,
        modified_at_epoch_sec: row.get(4)?,
        linked: row.get::<_, i64>(5)? != 0,
    })
}

impl VeloxDatabase {
    /// The next files of a source to read: those of movies and shows first,
    /// newest first, then the unrecognized ones. Only library files.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn media_info_candidates(
        &self,
        source_id: u64,
        limit: usize,
    ) -> Result<Vec<MediaInfoTarget>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare_cached(&candidates_sql())?;
        let rows = stmt.query_map(
            params![source_id as i64, i64::try_from(limit).unwrap_or(i64::MAX)],
            target_from_row,
        )?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// Those of `file_ids` that are library files still to be read, in the
    /// order given.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn media_info_targets(
        &self,
        file_ids: &[u64],
    ) -> Result<Vec<MediaInfoTarget>, StorageError> {
        self.targets_where(file_ids, "AND in_library != 0")
    }

    /// Like [`Self::media_info_targets`], for files that have been played and
    /// are outside the media library.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn played_media_info_targets(
        &self,
        file_ids: &[u64],
    ) -> Result<Vec<MediaInfoTarget>, StorageError> {
        self.targets_where(file_ids, "AND in_library = 0")
    }

    fn targets_where(
        &self,
        file_ids: &[u64],
        condition: &str,
    ) -> Result<Vec<MediaInfoTarget>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {TARGET_COLUMNS}
             WHERE id = ?1 AND probed = 0 {condition}
               AND missing_since_epoch_sec IS NULL
               AND EXISTS (SELECT 1 FROM sources s
                           WHERE s.id = files.source_id AND s.removed_at_epoch_sec IS NULL)"
        ))?;
        let mut targets = Vec::new();
        for &file_id in file_ids {
            let target = stmt
                .query_row(params![file_id as i64], target_from_row)
                .optional()?;
            targets.extend(target);
        }
        Ok(targets)
    }

    /// Saves a batch of reads in one transaction, moving the library revision
    /// at most once. Returns the files whose record no longer matches the one
    /// that was read; nothing is written for those.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_media_info(&self, results: &[MediaInfoResult]) -> Result<Vec<u64>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let mut stale = Vec::new();
        let mut changed = false;
        for result in results {
            let current: Option<bool> = tx
                .query_row(
                    "SELECT size_bytes = ?2 AND modified_at_epoch_sec IS ?3
                            AND missing_since_epoch_sec IS NULL
                     FROM files WHERE id = ?1",
                    params![
                        result.file_id as i64,
                        result.size_bytes as i64,
                        result.modified_at_epoch_sec
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if current != Some(true) {
                stale.push(result.file_id);
                continue;
            }
            match &result.probe {
                Some(probe) if validate_tracks(&probe.tracks).is_ok() => {
                    changed |= apply_probe_on(&tx, result.file_id, probe)?;
                }
                // Never over a read that worked.
                _ => {
                    tx.execute(
                        "UPDATE files SET probed = 2 WHERE id = ?1 AND probed = 0",
                        params![result.file_id as i64],
                    )?;
                }
            }
        }
        if changed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(stale)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn the_next_file_comes_straight_from_the_index() {
        let db = VeloxDatabase::open(":memory:").unwrap();
        {
            let conn = db.write_conn().unwrap();
            conn.execute_batch(
                "INSERT INTO sources (id, kind, name, address, created_at_epoch_sec)
                 VALUES (1, 'webdav', 'a', 'a', 0);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50000)
                 INSERT INTO files (source_id, locator, first_seen_at_epoch_sec, in_library,
                                    probed, linked)
                 SELECT 1, 'f' || i, i / 100, 1, (i % 5 = 0), (i % 3 = 0) FROM n;",
            )
            .unwrap();
        }
        let conn = db.read_conn().unwrap();
        let mut stmt = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {}", candidates_sql()))
            .unwrap();
        let plan: Vec<String> = stmt
            .query_map(params![1_i64, 16_i64], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let plan = plan.join("\n");
        assert!(plan.contains("idx_files_media_info"), "{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        drop(stmt);
        drop(conn);

        let started = Instant::now();
        let next = db.media_info_candidates(1, 16).unwrap();
        println!("next files out of 50000: {:?}", started.elapsed());
        assert_eq!(next.len(), 16);
        assert!(next.iter().all(|target| target.linked));
    }
}
