use crate::sources::{file_from_row, FILE_COLUMNS};
use crate::util::{bump_revision, now_epoch_sec};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use velox_model::library::{
    FileLinkInfo, FileMatchState, LibraryFile, LinkedEpisode, NewReviewGroup, ReviewCandidate,
    ReviewGroup, ReviewReason, ReviewReplaceResult, ReviewTarget,
};

fn target_from_str(value: &str) -> ReviewTarget {
    ReviewTarget::from_db_str(value).unwrap_or(ReviewTarget::Unknown)
}

fn load_review_group_rows(
    conn: &Connection,
    source_id: Option<u64>,
    include_muted: bool,
) -> Result<Vec<ReviewGroup>, StorageError> {
    let mut sql = String::from(
        "SELECT id, source_id, folder, target, title, year, reason, muted,
                known_show_tmdb_id, query_key, last_attempt_at_epoch_sec
         FROM review_groups WHERE 1 = 1",
    );
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(source_id) = source_id {
        sql.push_str(" AND source_id = ?");
        values.push(rusqlite::types::Value::Integer(source_id as i64));
    }
    if !include_muted {
        sql.push_str(" AND muted = 0");
    }
    sql.push_str(" ORDER BY id ASC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
        let id: i64 = row.get(0)?;
        let source_id: i64 = row.get(1)?;
        let target_raw: String = row.get(3)?;
        let reason_raw: String = row.get(6)?;
        let query_key: String = row.get(9)?;
        Ok(ReviewGroup {
            id: id as u64,
            source_id: source_id as u64,
            folder: row.get(2)?,
            target: target_from_str(&target_raw),
            title: row.get(4)?,
            year: row.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u16),
            reason: ReviewReason::from_db_str(&reason_raw).unwrap_or(ReviewReason::Offline),
            muted: row.get::<_, i64>(7)? != 0,
            known_show_tmdb_id: row.get::<_, Option<i64>>(8)?.map(|v| v.max(0) as u64),
            query_key,
            last_attempt_at_epoch_sec: row.get(10)?,
            file_ids: Vec::new(),
            candidates: Vec::new(),
        })
    })?;
    let mut groups = Vec::new();
    for row in rows {
        groups.push(row?);
    }
    Ok(groups)
}

fn load_review_group_rows_by_ids(
    conn: &Connection,
    ids: &[u64],
) -> Result<Vec<ReviewGroup>, StorageError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut groups = Vec::new();
    for id in ids {
        let mut stmt = conn.prepare(
            "SELECT id, source_id, folder, target, title, year, reason, muted,
                    known_show_tmdb_id, query_key, last_attempt_at_epoch_sec
             FROM review_groups WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![*id as i64], |row| {
            let id: i64 = row.get(0)?;
            let source_id: i64 = row.get(1)?;
            let target_raw: String = row.get(3)?;
            let reason_raw: String = row.get(6)?;
            let query_key: String = row.get(9)?;
            Ok(ReviewGroup {
                id: id as u64,
                source_id: source_id as u64,
                folder: row.get(2)?,
                target: target_from_str(&target_raw),
                title: row.get(4)?,
                year: row.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u16),
                reason: ReviewReason::from_db_str(&reason_raw).unwrap_or(ReviewReason::Offline),
                muted: row.get::<_, i64>(7)? != 0,
                known_show_tmdb_id: row.get::<_, Option<i64>>(8)?.map(|v| v.max(0) as u64),
                query_key,
                last_attempt_at_epoch_sec: row.get(10)?,
                file_ids: Vec::new(),
                candidates: Vec::new(),
            })
        })?;
        if let Some(row) = rows.next() {
            groups.push(row?);
        }
    }
    Ok(groups)
}

fn parse_candidate(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewCandidate> {
    let target_raw: String = row.get(0)?;
    let seasons_raw: String = row.get(7)?;
    let seasons: Vec<(u32, u32)> = serde_json::from_str(&seasons_raw).unwrap_or_default();
    Ok(ReviewCandidate {
        target: target_from_str(&target_raw),
        tmdb_id: row.get::<_, i64>(1)?.max(0) as u64,
        title: row.get(2)?,
        original_title: row.get(3)?,
        year: row.get::<_, Option<i64>>(4)?.map(|v| v.max(0) as u16),
        overview: row.get(5)?,
        poster_path: row.get(6)?,
        seasons,
        reasons_json: row.get(8)?,
    })
}

fn load_group_details(conn: &Connection, group: &mut ReviewGroup) -> Result<(), StorageError> {
    let mut stmt = conn.prepare(
        "SELECT file_id FROM review_group_files WHERE group_id = ?1 ORDER BY file_id ASC",
    )?;
    let rows = stmt.query_map(params![group.id as i64], |row| row.get::<_, i64>(0))?;
    for row in rows {
        group.file_ids.push(row? as u64);
    }
    let mut stmt = conn.prepare(
        "SELECT target, tmdb_id, title, original_title, year, overview, poster_path,
                seasons, reasons
         FROM review_candidates WHERE group_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![group.id as i64], parse_candidate)?;
    for row in rows {
        group.candidates.push(row?);
    }
    Ok(())
}

fn review_fingerprint(conn: &Connection, source_id: u64) -> Result<String, StorageError> {
    let mut rows = load_review_group_rows(conn, Some(source_id), true)?;
    fingerprint_groups(conn, &mut rows)
}

pub(crate) fn review_fingerprint_for_files(
    conn: &Connection,
    source_id: u64,
    file_ids: &[u64],
) -> Result<String, StorageError> {
    if file_ids.is_empty() {
        return Ok(String::new());
    }
    let placeholders = vec!["?"; file_ids.len()].join(", ");
    let sql = format!(
        "SELECT DISTINCT rg.id FROM review_groups rg
         JOIN review_group_files rgf ON rgf.group_id = rg.id
         WHERE rg.source_id = ?1 AND rgf.file_id IN ({placeholders})
         ORDER BY rg.id ASC"
    );
    let mut values: Vec<rusqlite::types::Value> =
        vec![rusqlite::types::Value::Integer(source_id as i64)];
    for file_id in file_ids {
        values.push(rusqlite::types::Value::Integer(*file_id as i64));
    }
    let ids: Vec<u64> = {
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            row.get::<_, i64>(0)
        })?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?.max(0) as u64);
        }
        ids
    };
    let mut rows = load_review_group_rows_by_ids(conn, &ids)?;
    fingerprint_groups(conn, &mut rows)
}

fn fingerprint_groups(conn: &Connection, rows: &mut [ReviewGroup]) -> Result<String, StorageError> {
    let mut parts: Vec<String> = Vec::new();
    for group in rows {
        load_group_details(conn, group)?;
        let mut file_ids = group.file_ids.clone();
        file_ids.sort_unstable();
        let candidates: Vec<String> = group
            .candidates
            .iter()
            .map(|item| {
                serde_json::to_string(&(
                    item.target.as_str(),
                    item.tmdb_id,
                    &item.title,
                    &item.original_title,
                    item.year,
                    &item.overview,
                    &item.poster_path,
                    &item.seasons,
                    &item.reasons_json,
                ))
                .unwrap_or_default()
            })
            .collect();
        parts.push(
            serde_json::to_string(&(
                &group.folder,
                group.target.as_str(),
                &group.title,
                group.year,
                group.reason.as_str(),
                group.muted,
                group.known_show_tmdb_id,
                &group.query_key,
                file_ids,
                candidates,
            ))
            .unwrap_or_default(),
        );
    }
    parts.sort();
    Ok(parts.join("\n"))
}

impl VeloxDatabase {
    /// True when the source already has any file rows.
    pub fn source_has_files(&self, source_id: u64) -> Result<bool, StorageError> {
        let conn = self.read_conn()?;
        let exists: i64 = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM files WHERE source_id = ?1)",
            params![source_id as i64],
            |row| row.get(0),
        )?;
        Ok(exists != 0)
    }

    /// Lists pending files for one source (or all sources) that are in the
    /// media library and not missing.
    pub fn list_pending_files(
        &self,
        source_id: Option<u64>,
    ) -> Result<Vec<LibraryFile>, StorageError> {
        let conn = self.read_conn()?;
        let mut sql = format!(
            "SELECT {FILE_COLUMNS} FROM files
             WHERE match_state = 'pending'
               AND missing_since_epoch_sec IS NULL
               AND in_library != 0
               AND source_id IN (SELECT id FROM sources WHERE removed_at_epoch_sec IS NULL)"
        );
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(source_id) = source_id {
            sql.push_str(" AND source_id = ?");
            values.push(rusqlite::types::Value::Integer(source_id as i64));
        }
        sql.push_str(" ORDER BY source_id ASC, folder ASC, id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            file_from_row(row, 0)
        })?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Lists pending files in a specific set of folders of a source.
    pub fn list_pending_files_in_folders(
        &self,
        source_id: u64,
        folders: &[String],
    ) -> Result<Vec<LibraryFile>, StorageError> {
        if folders.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.read_conn()?;
        let mut files = Vec::new();
        // SQLite allows at most 32766 bound parameters. Keep a safety margin
        // for the source id and apply a stable order across batches.
        for chunk in folders.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "SELECT {FILE_COLUMNS} FROM files
                 WHERE source_id = ?1
                   AND match_state = 'pending'
                   AND missing_since_epoch_sec IS NULL
                   AND in_library != 0
                   AND folder IN ({placeholders})
                 ORDER BY folder ASC, id ASC"
            );
            let mut values: Vec<rusqlite::types::Value> =
                vec![rusqlite::types::Value::Integer(source_id as i64)];
            for folder in chunk {
                values.push(rusqlite::types::Value::Text(folder.clone()));
            }
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
                file_from_row(row, 0)
            })?;
            for row in rows {
                files.push(row?);
            }
        }
        files.sort_by(|a, b| a.folder.cmp(&b.folder).then_with(|| a.id.cmp(&b.id)));
        Ok(files)
    }

    /// Lists pending files at or below a folder prefix.
    pub fn list_pending_files_under_folder(
        &self,
        source_id: u64,
        folder: &str,
    ) -> Result<Vec<LibraryFile>, StorageError> {
        self.list_pending_files_under_folder_scoped(source_id, folder, None)
    }

    /// Lists pending files at or below a folder prefix, optionally limiting
    /// how many folder levels below the prefix are included.
    pub fn list_pending_files_under_folder_scoped(
        &self,
        source_id: u64,
        folder: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<LibraryFile>, StorageError> {
        let conn = self.read_conn()?;
        let mut sql = format!(
            "SELECT {FILE_COLUMNS} FROM files
             WHERE source_id = ?1
               AND match_state = 'pending'
               AND missing_since_epoch_sec IS NULL
               AND in_library != 0"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(source_id as i64)];
        if folder.is_empty() {
            if let Some(depth) = max_depth {
                sql.push_str(
                    " AND (folder = '' OR
                       (length(folder) - length(replace(folder, '/', ''))) <= ?2)",
                );
                values.push(rusqlite::types::Value::Integer(
                    depth.saturating_sub(1) as i64
                ));
            }
        } else {
            let cap = max_depth.map(|depth| depth.saturating_sub(1) as i64);
            if let Some(cap) = cap {
                sql.push_str(
                    " AND (folder = ?2 OR (folder >= ?3 AND folder < ?4
                        AND (length(substr(folder, length(?2) + 2))
                             - length(replace(substr(folder, length(?2) + 2), '/', '')))
                            <= ?5))",
                );
                values.push(rusqlite::types::Value::Text(folder.to_string()));
                values.push(rusqlite::types::Value::Text(format!("{folder}/")));
                values.push(rusqlite::types::Value::Text(format!("{folder}0")));
                values.push(rusqlite::types::Value::Integer(cap));
            } else {
                sql.push_str(
                    " AND folder >= ?2 AND folder < ?4
                      AND (folder = ?2 OR folder >= ?3)",
                );
                values.push(rusqlite::types::Value::Text(folder.to_string()));
                values.push(rusqlite::types::Value::Text(format!("{folder}/")));
                values.push(rusqlite::types::Value::Text(format!("{folder}0")));
            }
        }
        sql.push_str(" ORDER BY folder ASC, id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            file_from_row(row, 0)
        })?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Lists pending files that do not belong to any review group.
    pub fn list_pending_files_not_in_review(
        &self,
        source_id: u64,
    ) -> Result<Vec<LibraryFile>, StorageError> {
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {FILE_COLUMNS} FROM files
             WHERE source_id = ?1
               AND match_state = 'pending'
               AND missing_since_epoch_sec IS NULL
               AND in_library != 0
               AND id NOT IN (SELECT file_id FROM review_group_files)
             ORDER BY folder ASC, id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![source_id as i64], |row| file_from_row(row, 0))?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Lists every present library video in one folder of a source.
    pub fn list_library_files_in_folder(
        &self,
        source_id: u64,
        folder: &str,
    ) -> Result<Vec<LibraryFile>, StorageError> {
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {FILE_COLUMNS} FROM files
             WHERE source_id = ?1 AND folder = ?2
               AND missing_since_epoch_sec IS NULL
               AND in_library != 0
             ORDER BY locator ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![source_id as i64, folder], |row| {
            file_from_row(row, 0)
        })?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Lists a whole source's present library videos, including matched ones.
    pub fn list_library_files_for_source(
        &self,
        source_id: u64,
    ) -> Result<Vec<LibraryFile>, StorageError> {
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {FILE_COLUMNS} FROM files
             WHERE source_id = ?1
               AND missing_since_epoch_sec IS NULL
               AND in_library != 0
             ORDER BY folder ASC, locator ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![source_id as i64], |row| file_from_row(row, 0))?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Lists matched library videos under a folder prefix (including the
    /// folder itself). Used to find existing episodes of a show across seasons.
    pub fn list_linked_files_under_folder(
        &self,
        source_id: u64,
        folder: &str,
    ) -> Result<Vec<LibraryFile>, StorageError> {
        self.list_linked_files_under_folder_scoped(source_id, folder, None)
    }

    /// Lists matched library videos under a folder prefix with an optional
    /// depth limit below the prefix.
    pub fn list_linked_files_under_folder_scoped(
        &self,
        source_id: u64,
        folder: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<LibraryFile>, StorageError> {
        let conn = self.read_conn()?;
        let mut sql = format!(
            "SELECT {FILE_COLUMNS} FROM files
             WHERE source_id = ?1
               AND match_state IN ('auto', 'manual')
               AND missing_since_epoch_sec IS NULL
               AND in_library != 0"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(source_id as i64)];
        if folder.is_empty() {
            if let Some(depth) = max_depth {
                sql.push_str(
                    " AND (folder = '' OR
                       (length(folder) - length(replace(folder, '/', ''))) <= ?2)",
                );
                values.push(rusqlite::types::Value::Integer(
                    depth.saturating_sub(1) as i64
                ));
            }
        } else {
            let cap = max_depth.map(|depth| depth.saturating_sub(1) as i64);
            if let Some(cap) = cap {
                sql.push_str(
                    " AND (folder = ?2 OR (folder >= ?3 AND folder < ?4
                        AND (length(substr(folder, length(?2) + 2))
                             - length(replace(substr(folder, length(?2) + 2), '/', '')))
                            <= ?5))",
                );
                values.push(rusqlite::types::Value::Text(folder.to_string()));
                values.push(rusqlite::types::Value::Text(format!("{folder}/")));
                values.push(rusqlite::types::Value::Text(format!("{folder}0")));
                values.push(rusqlite::types::Value::Integer(cap));
            } else {
                sql.push_str(
                    " AND folder >= ?2 AND folder < ?4
                      AND (folder = ?2 OR folder >= ?3)",
                );
                values.push(rusqlite::types::Value::Text(folder.to_string()));
                values.push(rusqlite::types::Value::Text(format!("{folder}/")));
                values.push(rusqlite::types::Value::Text(format!("{folder}0")));
            }
        }
        sql.push_str(" ORDER BY folder ASC, locator ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            file_from_row(row, 0)
        })?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Reads link targets already stored for files.
    pub fn list_file_links(&self, file_ids: &[u64]) -> Result<Vec<FileLinkInfo>, StorageError> {
        let conn = self.read_conn()?;
        let mut out = Vec::new();
        for file_id in file_ids {
            let Some(row) = conn
                .query_row(
                    "SELECT match_state FROM files WHERE id = ?1 AND missing_since_epoch_sec IS NULL",
                    params![*file_id as i64],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
            else {
                continue;
            };
            let match_state = match row.as_str() {
                "pending" => FileMatchState::Pending,
                "auto" => FileMatchState::Auto,
                "manual" => FileMatchState::Manual,
                "ignored" => FileMatchState::Ignored,
                _ => continue,
            };
            let movie: Option<(i64, Option<i64>)> = conn
                .query_row(
                    "SELECT mf.movie_id, m.tmdb_id
                     FROM movie_files mf JOIN movies m ON m.id = mf.movie_id
                     WHERE mf.file_id = ?1 ORDER BY mf.movie_id ASC LIMIT 1",
                    params![*file_id as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let mut episodes = Vec::new();
            let mut show_ids = Vec::new();
            {
                let mut stmt = conn.prepare(
                    "SELECT e.id, e.show_id, s.tmdb_id, e.season_number, e.episode_number
                     FROM episode_files ef
                     JOIN episodes e ON e.id = ef.episode_id
                     JOIN shows s ON s.id = e.show_id
                     WHERE ef.file_id = ?1
                     ORDER BY e.season_number ASC, e.episode_number ASC, e.id ASC",
                )?;
                let rows = stmt.query_map(params![*file_id as i64], |row| {
                    let episode_id: i64 = row.get(0)?;
                    let show_id: i64 = row.get(1)?;
                    let show_tmdb: Option<i64> = row.get(2)?;
                    let season: i64 = row.get(3)?;
                    let episode: i64 = row.get(4)?;
                    Ok(LinkedEpisode {
                        episode_id: episode_id as u64,
                        show_id: show_id as u64,
                        show_tmdb_id: show_tmdb.map(|v| v.max(0) as u64),
                        season_number: season.max(0) as u32,
                        episode_number: episode.max(0) as u32,
                    })
                })?;
                for row in rows {
                    let episode = row?;
                    if !show_ids.contains(&episode.show_id) {
                        show_ids.push(episode.show_id);
                    }
                    episodes.push(episode);
                }
            }
            out.push(FileLinkInfo {
                file_id: *file_id,
                match_state,
                movie_id: movie.as_ref().map(|v| v.0 as u64),
                movie_tmdb_id: movie.and_then(|v| v.1).map(|v| v.max(0) as u64),
                show_ids,
                episodes,
            });
        }
        Ok(out)
    }

    /// Replaces all review groups of a source using freshly matched groups.
    ///
    /// Files no longer pending are skipped, empty groups are dropped and mute
    /// state is carried over from the previous groups containing the same
    /// files: a new group stays muted only when at least one file was in a
    /// muted group and no file was in an unmuted group.
    pub fn replace_review_groups(
        &self,
        source_id: u64,
        groups: &[NewReviewGroup],
    ) -> Result<ReviewReplaceResult, StorageError> {
        self.replace_review_groups_inner(source_id, None, groups)
    }

    /// Replaces review groups only for the files processed in one matching
    /// pass, leaving groups for untouched pending files intact.
    pub fn replace_review_groups_subset(
        &self,
        source_id: u64,
        touched_file_ids: &[u64],
        groups: &[NewReviewGroup],
    ) -> Result<ReviewReplaceResult, StorageError> {
        self.replace_review_groups_inner(source_id, Some(touched_file_ids), groups)
    }

    fn replace_review_groups_inner(
        &self,
        source_id: u64,
        touched_file_ids: Option<&[u64]>,
        groups: &[NewReviewGroup],
    ) -> Result<ReviewReplaceResult, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let before = match touched_file_ids {
            Some(ids) => review_fingerprint_for_files(&tx, source_id, ids)?,
            None => review_fingerprint(&tx, source_id)?,
        };
        let old_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM review_groups WHERE source_id = ?1",
            params![source_id as i64],
            |row| row.get(0),
        )?;
        let result =
            replace_review_groups_in_tx(&tx, source_id, touched_file_ids, groups, None, false)?;
        let after = match touched_file_ids {
            Some(ids) => review_fingerprint_for_files(&tx, source_id, ids)?,
            None => review_fingerprint(&tx, source_id)?,
        };
        if before != after
            || (old_count > 0 && touched_file_ids.is_none() && result.groups_saved == 0)
        {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(result)
    }

    /// Counts files currently attached to review groups.
    pub fn count_review_files(&self, source_id: Option<u64>) -> Result<u64, StorageError> {
        let conn = self.read_conn()?;
        let count: i64 = match source_id {
            Some(source_id) => conn.query_row(
                "SELECT COUNT(*) FROM review_group_files rgf
                 JOIN review_groups rg ON rg.id = rgf.group_id
                 WHERE rg.source_id = ?1",
                params![source_id as i64],
                |row| row.get(0),
            )?,
            None => conn.query_row("SELECT COUNT(*) FROM review_group_files", [], |row| {
                row.get(0)
            })?,
        };
        Ok(count.max(0) as u64)
    }

    /// Lists review groups, optionally filtered to one source and muted state.
    pub fn list_review_groups(
        &self,
        source_id: Option<u64>,
        include_muted: bool,
    ) -> Result<Vec<ReviewGroup>, StorageError> {
        let conn = self.read_conn()?;
        let mut rows = load_review_group_rows(&conn, source_id, include_muted)?;
        for group in &mut rows {
            load_group_details(&conn, group)?;
        }
        Ok(rows)
    }

    /// Lists review groups containing any of the given files.
    pub fn list_review_groups_for_files(
        &self,
        source_id: u64,
        file_ids: &[u64],
    ) -> Result<Vec<ReviewGroup>, StorageError> {
        if file_ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.read_conn()?;
        let placeholders = vec!["?"; file_ids.len()].join(", ");
        let sql = format!(
            "SELECT DISTINCT rg.id FROM review_groups rg
             JOIN review_group_files rgf ON rgf.group_id = rg.id
             WHERE rg.source_id = ?1 AND rgf.file_id IN ({placeholders})
             ORDER BY rg.id ASC"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(source_id as i64)];
        for file_id in file_ids {
            values.push(rusqlite::types::Value::Integer(*file_id as i64));
        }
        let ids: Vec<u64> = {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
                row.get::<_, i64>(0)
            })?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?.max(0) as u64);
            }
            ids
        };
        let mut groups = load_review_group_rows_by_ids(&conn, &ids)?;
        for group in &mut groups {
            load_group_details(&conn, group)?;
        }
        Ok(groups)
    }

    /// Counts review groups, optionally filtered to one source and mute state.
    pub fn count_review_groups(
        &self,
        source_id: Option<u64>,
        include_muted: bool,
    ) -> Result<u64, StorageError> {
        let conn = self.read_conn()?;
        let count: i64 = match (source_id, include_muted) {
            (Some(source_id), true) => conn.query_row(
                "SELECT COUNT(*) FROM review_groups WHERE source_id = ?1",
                params![source_id as i64],
                |row| row.get(0),
            )?,
            (Some(source_id), false) => conn.query_row(
                "SELECT COUNT(*) FROM review_groups WHERE source_id = ?1 AND muted = 0",
                params![source_id as i64],
                |row| row.get(0),
            )?,
            (None, true) => {
                conn.query_row("SELECT COUNT(*) FROM review_groups", [], |row| row.get(0))?
            }
            (None, false) => conn.query_row(
                "SELECT COUNT(*) FROM review_groups WHERE muted = 0",
                [],
                |row| row.get(0),
            )?,
        };
        Ok(count.max(0) as u64)
    }

    /// Mutes or unmutes one review group.
    pub fn set_review_muted(&self, group_id: u64, muted: bool) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE review_groups SET muted = ?1 WHERE id = ?2 AND muted != ?1",
            params![muted as i64, group_id as i64],
        )?;
        if changed > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Stores a cached show metadata payload for later runs.
    pub fn set_tmdb_show_cache(
        &self,
        tmdb_id: u64,
        language: &str,
        fetched_at_epoch_sec: i64,
        payload: &str,
    ) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "INSERT INTO tmdb_show_cache (tmdb_id, language, fetched_at_epoch_sec, payload)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(tmdb_id, language) DO UPDATE SET
                fetched_at_epoch_sec = excluded.fetched_at_epoch_sec,
                payload = excluded.payload",
            params![tmdb_id as i64, language, fetched_at_epoch_sec, payload],
        )?;
        Ok(())
    }

    /// Reads a cached show metadata payload for one language.
    pub fn get_tmdb_show_cache(
        &self,
        tmdb_id: u64,
        language: &str,
    ) -> Result<Option<(i64, String)>, StorageError> {
        let conn = self.read_conn()?;
        conn.query_row(
            "SELECT fetched_at_epoch_sec, payload FROM tmdb_show_cache
             WHERE tmdb_id = ?1 AND language = ?2",
            params![tmdb_id as i64, language],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(StorageError::from)
    }

    /// Reads the newest cached show payload in any language.
    pub fn get_tmdb_show_cache_any(
        &self,
        tmdb_id: u64,
    ) -> Result<Option<(i64, String)>, StorageError> {
        let conn = self.read_conn()?;
        conn.query_row(
            "SELECT fetched_at_epoch_sec, payload FROM tmdb_show_cache
             WHERE tmdb_id = ?1
             ORDER BY fetched_at_epoch_sec DESC LIMIT 1",
            params![tmdb_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(StorageError::from)
    }

    /// Stores a cached season payload for later runs.
    pub fn set_tmdb_season_cache(
        &self,
        tmdb_id: u64,
        season_number: u32,
        language: &str,
        fetched_at_epoch_sec: i64,
        payload: &str,
    ) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "INSERT INTO tmdb_season_cache (
                tmdb_id, season_number, language, fetched_at_epoch_sec, payload
             ) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(tmdb_id, season_number, language) DO UPDATE SET
                fetched_at_epoch_sec = excluded.fetched_at_epoch_sec,
                payload = excluded.payload",
            params![
                tmdb_id as i64,
                season_number as i64,
                language,
                fetched_at_epoch_sec,
                payload
            ],
        )?;
        Ok(())
    }

    /// Reads a cached season payload for one language.
    pub fn get_tmdb_season_cache(
        &self,
        tmdb_id: u64,
        season_number: u32,
        language: &str,
    ) -> Result<Option<(i64, String)>, StorageError> {
        let conn = self.read_conn()?;
        conn.query_row(
            "SELECT fetched_at_epoch_sec, payload FROM tmdb_season_cache
             WHERE tmdb_id = ?1 AND season_number = ?2 AND language = ?3",
            params![tmdb_id as i64, season_number as i64, language],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(StorageError::from)
    }

    /// Returns the current time helper used by tests and pipeline bookkeeping.
    pub fn now_epoch_sec(&self) -> i64 {
        now_epoch_sec()
    }
}

pub(crate) fn replace_review_groups_in_tx(
    tx: &Connection,
    source_id: u64,
    touched_file_ids: Option<&[u64]>,
    groups: &[NewReviewGroup],
    pre_mute: Option<HashMap<u64, bool>>,
    bump: bool,
) -> Result<ReviewReplaceResult, StorageError> {
    let now = now_epoch_sec();
    let mut old_mute: HashMap<u64, bool> = match pre_mute {
        Some(map) => map,
        None => {
            let mut map = HashMap::new();
            let mut stmt = tx.prepare(
                "SELECT rgf.file_id, rg.muted
                 FROM review_group_files rgf
                 JOIN review_groups rg ON rg.id = rgf.group_id
                 WHERE rg.source_id = ?1",
            )?;
            let rows = stmt.query_map(params![source_id as i64], |row| {
                Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? != 0))
            })?;
            for row in rows {
                let (file_id, muted) = row?;
                map.insert(file_id, muted);
            }
            map
        }
    };
    let _ = &mut old_mute;
    match touched_file_ids {
        None => {
            tx.execute(
                "DELETE FROM review_groups WHERE source_id = ?1",
                params![source_id as i64],
            )?;
        }
        Some(ids) => {
            let mut stmt = tx.prepare("DELETE FROM review_group_files WHERE file_id = ?1")?;
            for file_id in ids {
                stmt.execute(params![*file_id as i64])?;
            }
        }
    }
    let mut saved = 0_u64;
    let mut files_in_review = 0_u64;
    for group in groups {
        let mut valid_files = Vec::new();
        for file_id in &group.file_ids {
            let valid: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM files
                     WHERE id = ?1 AND source_id = ?2
                       AND match_state = 'pending'
                       AND missing_since_epoch_sec IS NULL
                       AND in_library != 0",
                    params![*file_id as i64, source_id as i64],
                    |row| row.get(0),
                )
                .optional()?;
            if valid.is_some() && !valid_files.contains(file_id) {
                valid_files.push(*file_id);
            }
        }
        if valid_files.is_empty() {
            continue;
        }
        let any_muted = valid_files
            .iter()
            .any(|file_id| old_mute.get(file_id).copied().unwrap_or(false));
        let any_unmuted = valid_files
            .iter()
            .any(|file_id| matches!(old_mute.get(file_id), Some(false)));
        let muted = any_muted && !any_unmuted;
        tx.execute(
            "INSERT INTO review_groups (
                source_id, folder, target, title, year, reason, muted,
                known_show_tmdb_id, query_key, last_attempt_at_epoch_sec,
                created_at_epoch_sec
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                source_id as i64,
                group.folder,
                group.target.as_str(),
                group.title,
                group.year.map(|v| v as i64),
                group.reason.as_str(),
                muted as i64,
                group.known_show_tmdb_id.map(|v| v as i64),
                group.query_key,
                group.last_attempt_at_epoch_sec,
                now,
            ],
        )?;
        let group_id = tx.last_insert_rowid();
        for file_id in &valid_files {
            tx.execute(
                "INSERT OR IGNORE INTO review_group_files (group_id, file_id)
                 VALUES (?1, ?2)",
                params![group_id, *file_id as i64],
            )?;
            files_in_review += 1;
        }
        for candidate in group.candidates.iter().take(8) {
            tx.execute(
                "INSERT INTO review_candidates (
                    group_id, target, tmdb_id, title, original_title, year,
                    overview, poster_path, seasons, reasons
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    group_id,
                    candidate.target.as_str(),
                    candidate.tmdb_id as i64,
                    candidate.title,
                    candidate.original_title,
                    candidate.year.map(|v| v as i64),
                    candidate.overview,
                    candidate.poster_path,
                    serde_json::to_string(&candidate.seasons).unwrap_or_else(|_| "[]".into()),
                    candidate.reasons_json,
                ],
            )?;
        }
        saved += 1;
    }
    if bump {
        bump_revision(tx)?;
    }
    Ok(ReviewReplaceResult {
        groups_saved: saved,
        files_in_review,
    })
}

impl VeloxDatabase {
    /// True when the source has completed at least one whole-source scan.
    pub fn source_has_completed_full_scan(&self, source_id: u64) -> Result<bool, StorageError> {
        let conn = self.read_conn()?;
        let found: i64 = conn.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM scans
                WHERE source_id = ?1 AND scope = '' AND status = 'completed'
             )",
            params![source_id as i64],
            |row| row.get(0),
        )?;
        Ok(found != 0)
    }

    /// When the last whole-source scan completed, if one ever did.
    pub fn last_completed_full_scan_at(&self, source_id: u64) -> Result<Option<i64>, StorageError> {
        let conn = self.read_conn()?;
        let finished: Option<i64> = conn.query_row(
            "SELECT MAX(finished_at_epoch_sec) FROM scans
             WHERE source_id = ?1 AND scope = '' AND status = 'completed'",
            params![source_id as i64],
            |row| row.get(0),
        )?;
        Ok(finished)
    }
}

impl VeloxDatabase {
    /// Deletes TMDB cache rows older than the given cutoff.
    pub fn prune_tmdb_cache(&self, older_than_epoch_sec: i64) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "DELETE FROM tmdb_show_cache WHERE fetched_at_epoch_sec < ?1",
            params![older_than_epoch_sec],
        )?;
        conn.execute(
            "DELETE FROM tmdb_season_cache WHERE fetched_at_epoch_sec < ?1",
            params![older_than_epoch_sec],
        )?;
        Ok(())
    }
}

impl VeloxDatabase {
    /// Lists distinct folders containing pending files of a source.
    pub fn list_pending_folders(&self, source_id: u64) -> Result<Vec<String>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT folder FROM files
             WHERE source_id = ?1
               AND match_state = 'pending'
               AND missing_since_epoch_sec IS NULL
               AND in_library != 0
             ORDER BY folder ASC",
        )?;
        let rows = stmt.query_map(params![source_id as i64], |row| row.get::<_, String>(0))?;
        let mut folders = Vec::new();
        for row in rows {
            folders.push(row?);
        }
        Ok(folders)
    }
}
