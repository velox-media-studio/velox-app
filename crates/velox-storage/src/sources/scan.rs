use super::moves::{
    apply_confirmed_move, load_move_rows, load_move_rows_by_ids, pair_move_candidates,
};
use super::*;

impl VeloxDatabase {
    /// Loads a compact snapshot of existing files in `(source_id, scope)` in
    /// one sequential scan on the read connection.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn load_scan_snapshot(
        &self,
        source_id: u64,
        scope: &str,
    ) -> Result<ScanSnapshot, StorageError> {
        let scope = normalize_folder_path(scope)?;
        let conn = self.read_conn()?;
        if scope.is_empty() {
            let source_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM files WHERE source_id = ?1",
                params![source_id as i64],
                |row| row.get(0),
            )?;
            if source_count <= 0 {
                return Ok(ScanSnapshot::default());
            }
            let total_count: i64 =
                conn.query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))?;
            let mut snapshot = ScanSnapshot::with_capacity(source_count as usize);
            // When this source holds a substantial share of the table, a single
            // sequential scan of the table leaf pages avoids millions of random
            // index->table rowid B-tree lookups that thrash SQLite's page cache.
            let sql = if source_count.saturating_mul(4) >= total_count {
                "SELECT id, locator, size_bytes, modified_at_epoch_sec, etag,
                        missing_since_epoch_sec IS NOT NULL, seen_in_scan != 0, in_library != 0
                 FROM files NOT INDEXED
                 WHERE source_id = ?1"
            } else {
                "SELECT id, locator, size_bytes, modified_at_epoch_sec, etag,
                        missing_since_epoch_sec IS NOT NULL, seen_in_scan != 0, in_library != 0
                 FROM files
                 WHERE source_id = ?1"
            };
            let mut stmt = conn.prepare_cached(sql)?;
            let mut rows = stmt.query(params![source_id as i64])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let locator = row
                    .get_ref(1)?
                    .as_str()
                    .map_err(rusqlite::Error::from)?;
                let size_bytes: i64 = row.get(2)?;
                let modified_at_epoch_sec: Option<i64> = row.get(3)?;
                let etag = row
                    .get_ref(4)?
                    .as_str_or_null()
                    .map_err(rusqlite::Error::from)?;
                let missing: bool = row.get(5)?;
                let seen_in_scan: bool = row.get(6)?;
                let in_library: bool = row.get(7)?;
                snapshot.push(
                    id as u64,
                    locator,
                    size_bytes.max(0) as u64,
                    modified_at_epoch_sec,
                    etag,
                    missing,
                    seen_in_scan,
                    in_library,
                );
            }
            Ok(snapshot)
        } else {
            let mut snapshot = ScanSnapshot::default();
            let prefix = format!("{scope}/");
            let mut stmt = conn.prepare_cached(
                "SELECT id, locator, size_bytes, modified_at_epoch_sec, etag,
                        missing_since_epoch_sec IS NOT NULL, seen_in_scan != 0, in_library != 0
                 FROM files
                 WHERE source_id = ?1
                   AND (locator = ?2 OR substr(locator, 1, length(?3)) = ?3)",
            )?;
            let mut rows = stmt.query(params![source_id as i64, scope, prefix])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let locator = row
                    .get_ref(1)?
                    .as_str()
                    .map_err(rusqlite::Error::from)?;
                let size_bytes: i64 = row.get(2)?;
                let modified_at_epoch_sec: Option<i64> = row.get(3)?;
                let etag = row
                    .get_ref(4)?
                    .as_str_or_null()
                    .map_err(rusqlite::Error::from)?;
                let missing: bool = row.get(5)?;
                let seen_in_scan: bool = row.get(6)?;
                let in_library: bool = row.get(7)?;
                snapshot.push(
                    id as u64,
                    locator,
                    size_bytes.max(0) as u64,
                    modified_at_epoch_sec,
                    etag,
                    missing,
                    seen_in_scan,
                    in_library,
                );
            }
            Ok(snapshot)
        }
    }

    /// Reads guard facts for an unchanged attachment-only scan.
    ///
    /// Returns `None` when the source no longer exists. Performs read-only
    /// SQLite access.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn scan_guard_info(
        &self,
        source_id: u64,
        scope: &str,
    ) -> Result<Option<ScanGuardInfo>, StorageError> {
        let scope = normalize_folder_path(scope)?;
        let conn = self.read_conn()?;
        let ready: Option<i64> = conn
            .query_row(
                "SELECT CASE WHEN available = 1 AND last_scan_status = 'completed'
                              THEN 1 ELSE 0 END
                 FROM sources
                 WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                params![source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        let Some(ready) = ready else {
            return Ok(None);
        };
        let has_files_in_scope = if scope.is_empty() {
            conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM files WHERE source_id = ?1)",
                params![source_id as i64],
                |row| row.get::<_, i64>(0),
            )? != 0
        } else {
            conn.query_row(
                "SELECT EXISTS (
                    SELECT 1 FROM files
                    WHERE source_id = ?1
                      AND (locator = ?2
                           OR substr(locator, 1, length(?2) + 1) = ?2 || '/')
                )",
                params![source_id as i64, scope],
                |row| row.get::<_, i64>(0),
            )? != 0
        };
        let attachment_folders: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT folder) FROM folder_attachments WHERE source_id = ?1",
            params![source_id as i64],
            |row| row.get(0),
        )?;
        let has_in_progress_scan = conn.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM scans WHERE source_id = ?1 AND status = 'in_progress'
            )",
            params![source_id as i64],
            |row| row.get::<_, i64>(0),
        )? != 0;
        Ok(Some(ScanGuardInfo {
            source_ready: ready != 0,
            has_files_in_scope,
            attachment_folders: attachment_folders.max(0) as u64,
            has_in_progress_scan,
        }))
    }

    /// Starts a scan session for an active source covering the whole source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn begin_scan(&self, source_id: u64) -> Result<ScanSession, StorageError> {
        self.begin_scan_in_scope(source_id, "")
    }

    /// Starts a scan session for an active source limited to `scope`.
    ///
    /// `scope` is a folder path relative to the source; the empty string means
    /// the whole source. Any older unfinished scan of the same source is
    /// interrupted, regardless of scope.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn begin_scan_in_scope(
        &self,
        source_id: u64,
        scope: &str,
    ) -> Result<ScanSession, StorageError> {
        let scope = normalize_folder_path(scope)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT id FROM sources
                 WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                params![source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::NotFound {
                entity: "source",
                id: source_id,
            });
        }
        let started_at = now_epoch_sec();
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id IN (
                SELECT id FROM scans WHERE source_id = ?1 AND status = 'in_progress'
            )",
            params![source_id as i64],
        )?;
        tx.execute(
            "UPDATE scans SET status = 'interrupted', finished_at_epoch_sec = ?1
             WHERE source_id = ?2 AND status = 'in_progress'",
            params![started_at, source_id as i64],
        )?;
        tx.execute(
            "INSERT INTO scans (source_id, scope, started_at_epoch_sec, status)
             VALUES (?1, ?2, ?3, 'in_progress')",
            params![source_id as i64, scope, started_at],
        )?;
        let id = tx.last_insert_rowid() as u64;
        trim_scans(&tx, source_id as i64)?;
        tx.commit()?;
        Ok(ScanSession {
            id,
            source_id,
            scope,
            started_at_epoch_sec: started_at,
        })
    }

    /// Writes one batch of discovered files for a running scan and reports
    /// which files are new, changed and unchanged.
    ///
    /// Invalid locators are skipped and returned in `skipped` without blocking
    /// the rest of the batch. New files enter the media library according to
    /// the source's folder rules with a pending match state. Only size,
    /// modified time and ETag are compared. Unchanged files keep their
    /// existing probe results; changed files have probe results and tracks
    /// cleared.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_scan_batch(
        &self,
        scan_id: u64,
        files: &[ScannedFile],
    ) -> Result<ScanBatchResult, StorageError> {
        let mut skipped = Vec::new();
        let mut valid = Vec::with_capacity(files.len());
        for item in files {
            match validate_relative_path(&item.locator, false) {
                Ok(()) => valid.push(item),
                Err(error) => skipped.push(velox_model::library::SkippedFile {
                    locator: item.locator.clone(),
                    reason: error.to_string(),
                }),
            }
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let rules = load_source_rules(&tx, source_id as u64)?;
        let now = now_epoch_sec();
        let mut result = ScanBatchResult {
            scan_id,
            new_file_ids: Vec::new(),
            changed_file_ids: Vec::new(),
            unchanged_file_ids: Vec::new(),
            skipped,
        };
        let mut changed_any = false;

        let mut select_existing = tx.prepare_cached(
            "SELECT id, size_bytes, modified_at_epoch_sec, etag, missing_since_epoch_sec,
                    seen_in_scan, in_library
             FROM files WHERE source_id = ?1 AND locator = ?2",
        )?;
        let mut update_seen_zero = tx.prepare_cached(
            "UPDATE files SET
                folder = ?1,
                size_bytes = ?2, modified_at_epoch_sec = ?3, etag = ?4,
                duration_ms = NULL, width = NULL, height = NULL,
                video_codec = NULL, hdr_format = NULL, audio_codec = NULL,
                audio_channels = NULL, bit_rate_bps = NULL,
                has_atmos = 0, probed = 0,
                frame_rate_milli = NULL, has_hdr10_plus = 0,
                best_audio = NULL, best_audio_channels = NULL,
                first_seen_at_epoch_sec = ?5,
                missing_since_epoch_sec = NULL, seen_in_scan = 1,
                in_library = ?6
             WHERE id = ?7",
        )?;
        let mut update_changed = tx.prepare_cached(
            "UPDATE files SET
                folder = ?1,
                size_bytes = ?2, modified_at_epoch_sec = ?3, etag = ?4,
                duration_ms = NULL, width = NULL, height = NULL,
                video_codec = NULL, hdr_format = NULL, audio_codec = NULL,
                audio_channels = NULL, bit_rate_bps = NULL, has_atmos = 0,
                probed = 0, frame_rate_milli = NULL, has_hdr10_plus = 0,
                best_audio = NULL, best_audio_channels = NULL,
                missing_since_epoch_sec = NULL, seen_in_scan = 1,
                in_library = ?5
             WHERE id = ?6",
        )?;
        let mut update_missing = tx.prepare_cached(
            "UPDATE files SET missing_since_epoch_sec = NULL,
                seen_in_scan = 1, in_library = ?1, etag = ?2
             WHERE id = ?3",
        )?;
        let mut update_meta = tx.prepare_cached(
            "UPDATE files SET seen_in_scan = 1, in_library = ?1, etag = ?2
             WHERE id = ?3",
        )?;
        let mut delete_tracks = tx.prepare_cached("DELETE FROM file_tracks WHERE file_id = ?1")?;
        let mut delete_bars = tx.prepare_cached("DELETE FROM file_bars WHERE file_id = ?1")?;
        let mut insert_file = tx.prepare_cached(
            "INSERT INTO files (
                source_id, locator, folder, size_bytes, modified_at_epoch_sec, etag,
                first_seen_at_epoch_sec, seen_in_scan, probed, in_library
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 0, ?8)",
        )?;
        let mut insert_seen = tx.prepare_cached(
            "INSERT OR IGNORE INTO scan_seen_files (scan_id, file_id, is_new)
             VALUES (?1, ?2, ?3)",
        )?;

        for item in valid {
            let mut inserted_new_row = false;
            let folder = folder_of_locator(&item.locator);
            let included = effective_rule_for_path(&rules, folder).included;
            let included_i64 = included as i64;
            let existing: Option<ExistingFileScanRow> = select_existing
                .query_row(params![source_id, item.locator], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                })
                .optional()?;

            let file_id = if let Some((
                id,
                old_size,
                old_modified,
                old_etag,
                missing_since,
                seen_in_scan,
                old_in_library,
            )) = existing
            {
                if seen_in_scan == 0 {
                    update_seen_zero.execute(params![
                        folder,
                        item.size_bytes as i64,
                        item.modified_at_epoch_sec,
                        item.etag,
                        now,
                        included_i64,
                        id,
                    ])?;
                    delete_tracks.execute(params![id])?;
                    delete_bars.execute(params![id])?;
                    crate::links::recompute_added_for_file(&tx, id as u64)?;
                    result.new_file_ids.push(id as u64);
                    changed_any = true;
                } else {
                    let etag_differs_without_modified = old_modified.is_none()
                        && item.modified_at_epoch_sec.is_none()
                        && old_etag.as_deref() != item.etag.as_deref();
                    let changed = old_size != item.size_bytes as i64
                        || old_modified != item.modified_at_epoch_sec
                        || etag_differs_without_modified;
                    if changed {
                        update_changed.execute(params![
                            folder,
                            item.size_bytes as i64,
                            item.modified_at_epoch_sec,
                            item.etag,
                            included_i64,
                            id,
                        ])?;
                        delete_tracks.execute(params![id])?;
                        delete_bars.execute(params![id])?;
                        result.changed_file_ids.push(id as u64);
                        changed_any = true;
                    } else if missing_since.is_some() {
                        update_missing.execute(params![included_i64, item.etag, id])?;
                        result.unchanged_file_ids.push(id as u64);
                        changed_any = true;
                    } else {
                        let etag_changed = old_etag.as_deref() != item.etag.as_deref();
                        let membership_changed = old_in_library != included_i64;
                        if etag_changed || membership_changed {
                            update_meta.execute(params![included_i64, item.etag, id])?;
                            changed_any = true;
                        }
                        result.unchanged_file_ids.push(id as u64);
                    }
                }
                id
            } else {
                insert_file.execute(params![
                    source_id,
                    item.locator,
                    folder,
                    item.size_bytes as i64,
                    item.modified_at_epoch_sec,
                    item.etag,
                    now,
                    included_i64,
                ])?;
                let id = tx.last_insert_rowid();
                result.new_file_ids.push(id as u64);
                changed_any = true;
                inserted_new_row = true;
                id
            };
            insert_seen.execute(params![scan_id as i64, file_id, inserted_new_row as i64])?;
        }
        drop(select_existing);
        drop(update_seen_zero);
        drop(update_changed);
        drop(update_missing);
        drop(update_meta);
        drop(delete_tracks);
        drop(delete_bars);
        drop(insert_file);
        drop(insert_seen);
        if changed_any {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(result)
    }

    /// Writes probe results and tracks for a known file in one transaction
    /// and marks it probed.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_file_probe(&self, file_id: u64, probe: &FileProbe) -> Result<(), StorageError> {
        validate_tracks(&probe.tracks)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        if apply_probe_on(&tx, file_id, probe)? {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Lists files that have not been probed yet, in batches.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_unprobed_files(&self, limit: usize) -> Result<Vec<LibraryFile>, StorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {FILE_COLUMNS} FROM present_files
             WHERE probed = 0
             ORDER BY id ASC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], |row| file_from_row(row, 0))?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Finds possible rename/move pairs for a running scan.
    ///
    /// Old candidates are previously seen files of the source that were not
    /// seen in this scan and are not already missing. New candidates are files
    /// inserted during this scan. A pair requires equal size of at least
    /// [`MIN_MOVED_FILE_BYTES`], both modification times present and at most
    /// [`MOVE_TIME_TOLERANCE_SECS`] seconds apart. Ambiguous groups are
    /// resolved only by an identical file name that is unique on both sides.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn find_move_candidates(&self, scan_id: u64) -> Result<Vec<MoveCandidate>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let old_rows = load_move_rows(
            &tx,
            "SELECT f.id, f.locator, f.size_bytes, f.modified_at_epoch_sec,
                    f.missing_since_epoch_sec IS NOT NULL
             FROM files f
             WHERE f.source_id = ?1
               AND f.seen_in_scan != 0
               AND NOT EXISTS (
                   SELECT 1 FROM scan_seen_files s
                   WHERE s.scan_id = ?2 AND s.file_id = f.id
               )
             ORDER BY f.id ASC",
            source_id,
            scan_id,
        )?;
        if old_rows.is_empty() {
            tx.commit()?;
            return Ok(Vec::new());
        }
        let new_rows = load_move_rows(
            &tx,
            "SELECT f.id, f.locator, f.size_bytes, f.modified_at_epoch_sec, 0
             FROM files f
             JOIN scan_seen_files s ON s.file_id = f.id AND s.scan_id = ?2
             WHERE f.source_id = ?1 AND s.is_new = 1
             ORDER BY f.id ASC",
            source_id,
            scan_id,
        )?;
        let candidates = pair_move_candidates(&old_rows, &new_rows);
        tx.commit()?;
        Ok(candidates)
    }

    /// Finds move candidates using a caller-supplied list of unseen file IDs
    /// (avoiding a full-table `NOT EXISTS` scan over unchanged files).
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn find_move_candidates_for_unseen(
        &self,
        scan_id: u64,
        unseen_ids: &[u64],
    ) -> Result<Vec<MoveCandidate>, StorageError> {
        if unseen_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let old_rows = load_move_rows_by_ids(&tx, source_id, scan_id, unseen_ids)?;
        if old_rows.is_empty() {
            tx.commit()?;
            return Ok(Vec::new());
        }
        let new_rows = load_move_rows(
            &tx,
            "SELECT f.id, f.locator, f.size_bytes, f.modified_at_epoch_sec, 0
             FROM files f
             JOIN scan_seen_files s ON s.file_id = f.id AND s.scan_id = ?2
             WHERE f.source_id = ?1 AND s.is_new = 1
             ORDER BY f.id ASC",
            source_id,
            scan_id,
        )?;
        let candidates = pair_move_candidates(&old_rows, &new_rows);
        tx.commit()?;
        Ok(candidates)
    }

    /// Finishes a scan successfully with the original defaults.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn finish_scan(
        &self,
        scan_id: u64,
        allow_empty: bool,
        unreadable_folders: &[String],
    ) -> Result<ScanFinish, StorageError> {
        self.finish_scan_with_options(
            scan_id,
            &FinishScanOptions {
                allow_empty,
                unreadable_folders: unreadable_folders.to_vec(),
                moves: Vec::new(),
                scanned_folders: None,
            },
        )
    }

    /// Finishes a scan successfully, applying confirmed moves and optional
    /// attachment pruning in the same transaction.
    ///
    /// Unseen files are only marked missing inside the scan's scope, outside
    /// unreadable folders, and only when the scan was not rejected as an
    /// unexpected empty scan. Confirmed moves keep the old file id and all of
    /// its associations while updating its location, and remove the newly
    /// inserted duplicate row.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn finish_scan_with_options(
        &self,
        scan_id: u64,
        options: &FinishScanOptions,
    ) -> Result<ScanFinish, StorageError> {
        self.finish_scan_inner(scan_id, options, None)
    }

    /// Finishes a scan using a caller-supplied list of unseen file IDs and total
    /// seen file count, avoiding a full-table `NOT IN` scan when unchanged files
    /// were matched in memory.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn finish_scan_with_unseen(
        &self,
        scan_id: u64,
        options: &FinishScanOptions,
        unseen_file_ids: &[u64],
        files_seen_override: u64,
    ) -> Result<ScanFinish, StorageError> {
        self.finish_scan_inner(
            scan_id,
            options,
            Some((unseen_file_ids, files_seen_override)),
        )
    }

    fn finish_scan_inner(
        &self,
        scan_id: u64,
        options: &FinishScanOptions,
        unseen_override: Option<(&[u64], u64)>,
    ) -> Result<ScanFinish, StorageError> {
        let mut normalized_unreadable = Vec::with_capacity(options.unreadable_folders.len());
        for folder in &options.unreadable_folders {
            normalized_unreadable.push(normalize_folder_path(folder)?);
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String, String)> = tx
            .query_row(
                "SELECT source_id, status, scope FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (source_id, status, scope) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let rules = load_source_rules(&tx, source_id as u64)?;
        let now = now_epoch_sec();
        let has_play_states: bool =
            tx.query_row("SELECT EXISTS (SELECT 1 FROM play_states)", [], |row| {
                row.get::<_, i64>(0)
            })? != 0;
        let has_links: bool = tx.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM movie_files
                UNION ALL SELECT 1 FROM episode_files
                LIMIT 1
            )",
            [],
            |row| row.get::<_, i64>(0),
        )? != 0;
        let mut moved = 0_u64;
        for mv in &options.moves {
            if apply_confirmed_move(
                &tx,
                scan_id,
                source_id,
                &rules,
                mv,
                has_play_states,
                has_links,
            )? {
                moved += 1;
            }
        }
        let files_seen: i64 = if let Some((_, total_seen)) = unseen_override {
            total_seen as i64
        } else {
            tx.query_row(
                "SELECT COUNT(*) FROM scan_seen_files WHERE scan_id = ?1",
                params![scan_id as i64],
                |row| row.get(0),
            )?
        };
        let has_any_files: bool = if scope.is_empty() {
            tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM files WHERE source_id = ?1)",
                params![source_id],
                |row| row.get::<_, i64>(0),
            )? != 0
        } else {
            tx.query_row(
                "SELECT EXISTS (
                    SELECT 1 FROM files
                    WHERE source_id = ?1
                      AND (locator = ?2
                           OR substr(locator, 1, length(?2) + 1) = ?2 || '/')
                )",
                params![source_id, scope],
                |row| row.get::<_, i64>(0),
            )? != 0
        };
        let empty_scan_skipped =
            scope.is_empty() && files_seen == 0 && has_any_files && !options.allow_empty;
        let marked = if empty_scan_skipped {
            0
        } else {
            let candidates: Vec<(i64, String)> = if let Some((unseen_ids, _)) = unseen_override {
                if unseen_ids.is_empty() {
                    Vec::new()
                } else if unseen_ids.len() > 4096 {
                    let wanted: HashSet<i64> = unseen_ids.iter().map(|&id| id as i64).collect();
                    let mut stmt = tx.prepare(
                        "SELECT id, locator FROM files
                         WHERE source_id = ?1
                           AND in_library = 1
                           AND seen_in_scan != 0
                           AND missing_since_epoch_sec IS NULL
                           AND id NOT IN (
                               SELECT file_id FROM scan_seen_files WHERE scan_id = ?2
                           )",
                    )?;
                    let rows = stmt.query_map(params![source_id, scan_id as i64], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                    })?;
                    let mut list = Vec::new();
                    for row in rows {
                        let pair = row?;
                        if wanted.contains(&pair.0) {
                            list.push(pair);
                        }
                    }
                    list
                } else {
                    let mut stmt = tx.prepare_cached(
                        "SELECT id, locator FROM files
                         WHERE id = ?1
                           AND source_id = ?2
                           AND in_library = 1
                           AND seen_in_scan != 0
                           AND missing_since_epoch_sec IS NULL
                           AND NOT EXISTS (
                               SELECT 1 FROM scan_seen_files s
                               WHERE s.scan_id = ?3 AND s.file_id = files.id
                           )",
                    )?;
                    let mut list = Vec::with_capacity(unseen_ids.len());
                    for &id in unseen_ids {
                        if let Some(row) = stmt
                            .query_row(params![id as i64, source_id, scan_id as i64], |row| {
                                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                            })
                            .optional()?
                        {
                            list.push(row);
                        }
                    }
                    list
                }
            } else {
                let mut stmt = tx.prepare(
                    "SELECT id, locator FROM files
                     WHERE source_id = ?1
                       AND in_library = 1
                       AND seen_in_scan != 0
                       AND missing_since_epoch_sec IS NULL
                       AND id NOT IN (
                           SELECT file_id FROM scan_seen_files WHERE scan_id = ?2
                       )",
                )?;
                let rows = stmt.query_map(params![source_id, scan_id as i64], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut list = Vec::new();
                for row in rows {
                    list.push(row?);
                }
                list
            };
            let mut marked = 0_u64;
            let mut update = tx.prepare(
                "UPDATE files SET missing_since_epoch_sec = ?1
                 WHERE id = ?2 AND missing_since_epoch_sec IS NULL",
            )?;
            for (id, locator) in candidates {
                if !scope.is_empty() && !path_within_folder(&locator, &scope) {
                    continue;
                }
                if normalized_unreadable
                    .iter()
                    .any(|folder| path_within_folder(&locator, folder))
                {
                    continue;
                }
                marked += update.execute(params![now, id])? as u64;
            }
            marked
        };
        let mut attachments_deleted = 0_u64;
        if !empty_scan_skipped {
            if let Some(scanned_folders) = &options.scanned_folders {
                let scanned: HashSet<&str> = scanned_folders.iter().map(String::as_str).collect();
                let attachment_rows: Vec<(String, String, String)> = {
                    let mut stmt = tx.prepare(
                        "SELECT folder, name, kind FROM folder_attachments
                         WHERE source_id = ?1
                         ORDER BY folder, name",
                    )?;
                    let rows = stmt.query_map(params![source_id], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })?;
                    let mut list = Vec::new();
                    for row in rows {
                        list.push(row?);
                    }
                    list
                };
                let mut by_folder: std::collections::BTreeMap<String, Vec<(String, String)>> =
                    std::collections::BTreeMap::new();
                for (folder, name, kind) in attachment_rows {
                    by_folder.entry(folder).or_default().push((name, kind));
                }
                for (folder, rows) in by_folder {
                    if scanned.contains(folder.as_str()) {
                        continue;
                    }
                    let in_scope = scope.is_empty()
                        || folder == scope
                        || folder
                            .strip_prefix(&scope)
                            .is_some_and(|rest| rest.starts_with('/'));
                    if !in_scope {
                        continue;
                    }
                    if normalized_unreadable.iter().any(|unreadable| {
                        path_within_folder(&folder, unreadable)
                            || path_within_folder(unreadable, &folder)
                    }) {
                        continue;
                    }
                    let nfo_names: Vec<&str> = rows
                        .iter()
                        .filter(|(_, kind)| kind == "nfo")
                        .map(|(name, _)| name.as_str())
                        .collect();
                    attachments_deleted += tx.execute(
                        "DELETE FROM folder_attachments WHERE source_id = ?1 AND folder = ?2",
                        params![source_id, folder],
                    )? as u64;
                    if !nfo_names.is_empty() {
                        let tvshow = nfo_names
                            .iter()
                            .any(|name| name.eq_ignore_ascii_case("tvshow.nfo"));
                        crate::links::reset_auto_match_in_folder(
                            &tx,
                            source_id as u64,
                            &folder,
                            tvshow,
                        )?;
                    }
                }
            }
        }
        tx.execute(
            "UPDATE scans SET status = 'completed', finished_at_epoch_sec = ?1,
                files_seen = ?2
             WHERE id = ?3",
            params![now, files_seen, scan_id as i64],
        )?;
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
        )?;
        let source_state_changed: bool = tx.query_row(
            "SELECT available != 1
                    OR COALESCE(last_scan_status, '') != 'completed'
                    OR last_scan_message IS NOT NULL
             FROM sources WHERE id = ?1",
            params![source_id],
            |row| row.get::<_, i64>(0),
        )? != 0;
        tx.execute(
            "UPDATE sources SET available = 1, last_scan_at_epoch_sec = ?1,
                last_scan_status = 'completed', last_scan_message = NULL
             WHERE id = ?2",
            params![now, source_id],
        )?;
        trim_scans(&tx, source_id)?;
        if moved > 0 || marked > 0 || attachments_deleted > 0 || source_state_changed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(ScanFinish {
            scan_id,
            source_id: source_id as u64,
            status: ScanStatus::Completed,
            files_seen: files_seen as u64,
            files_marked_missing: marked,
            files_moved: moved,
            empty_scan_skipped,
        })
    }

    /// Removes a file that was encountered in a running scan but must be
    /// ignored (for example a video with a late `.aria2` companion).
    ///
    /// New file rows are deleted; previously known files are removed from the
    /// scan's seen set so finishing treats them as not seen.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn discard_scanned_file(
        &self,
        scan_id: u64,
        locator: &str,
    ) -> Result<DiscardResult, StorageError> {
        validate_relative_path(locator, false)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let row: Option<(i64, i64)> = tx
            .query_row(
                "SELECT f.id, s.is_new
                 FROM files f
                 JOIN scan_seen_files s ON s.file_id = f.id AND s.scan_id = ?2
                 WHERE f.source_id = ?1 AND f.locator = ?3",
                params![source_id, scan_id as i64, locator],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((file_id, is_new)) = row else {
            tx.commit()?;
            return Ok(DiscardResult::NotScanned);
        };
        if is_new != 0 {
            tx.execute("DELETE FROM files WHERE id = ?1", params![file_id])?;
            bump_revision(&tx)?;
            tx.commit()?;
            Ok(DiscardResult::RemovedNew)
        } else {
            tx.execute(
                "DELETE FROM scan_seen_files WHERE scan_id = ?1 AND file_id = ?2",
                params![scan_id as i64, file_id],
            )?;
            tx.commit()?;
            Ok(DiscardResult::MarkedUnseen)
        }
    }

    /// Interrupts a scan (for example when a network share disconnects).
    ///
    /// No file is marked missing and the source is marked unavailable.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn abort_scan(&self, scan_id: u64) -> Result<ScanFinish, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let files_seen: i64 = tx.query_row(
            "SELECT COUNT(*) FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
            |row| row.get(0),
        )?;
        let now = now_epoch_sec();
        tx.execute(
            "UPDATE scans SET status = 'interrupted', finished_at_epoch_sec = ?1,
                files_seen = ?2
             WHERE id = ?3",
            params![now, files_seen, scan_id as i64],
        )?;
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
        )?;
        tx.execute(
            "UPDATE sources SET available = 0, last_scan_at_epoch_sec = ?1,
                last_scan_status = 'interrupted'
             WHERE id = ?2",
            params![now, source_id],
        )?;
        trim_scans(&tx, source_id)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(ScanFinish {
            scan_id,
            source_id: source_id as u64,
            status: ScanStatus::Interrupted,
            files_seen: files_seen as u64,
            files_marked_missing: 0,
            files_moved: 0,
            empty_scan_skipped: false,
        })
    }

    /// Cancels a scan because the user asked to stop it.
    ///
    /// Unlike aborting a disconnected source, cancelling does not change the
    /// source's availability flag. No file is marked missing.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn cancel_scan(&self, scan_id: u64) -> Result<ScanFinish, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let files_seen: i64 = tx.query_row(
            "SELECT COUNT(*) FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
            |row| row.get(0),
        )?;
        let now = now_epoch_sec();
        tx.execute(
            "UPDATE scans SET status = 'interrupted', finished_at_epoch_sec = ?1,
                files_seen = ?2
             WHERE id = ?3",
            params![now, files_seen, scan_id as i64],
        )?;
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
        )?;
        tx.execute(
            "UPDATE sources SET last_scan_at_epoch_sec = ?1,
                last_scan_status = 'interrupted'
             WHERE id = ?2",
            params![now, source_id],
        )?;
        trim_scans(&tx, source_id)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(ScanFinish {
            scan_id,
            source_id: source_id as u64,
            status: ScanStatus::Interrupted,
            files_seen: files_seen as u64,
            files_marked_missing: 0,
            files_moved: 0,
            empty_scan_skipped: false,
        })
    }

    /// Fails a scan with a message. No file is marked missing and the source
    /// is marked unavailable.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn fail_scan(&self, scan_id: u64, message: &str) -> Result<ScanFinish, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let files_seen: i64 = tx.query_row(
            "SELECT COUNT(*) FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
            |row| row.get(0),
        )?;
        let now = now_epoch_sec();
        tx.execute(
            "UPDATE scans SET status = 'failed', finished_at_epoch_sec = ?1,
                files_seen = ?2
             WHERE id = ?3",
            params![now, files_seen, scan_id as i64],
        )?;
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
        )?;
        tx.execute(
            "UPDATE sources SET available = 0, last_scan_at_epoch_sec = ?1,
                last_scan_status = 'failed', last_scan_message = ?2
             WHERE id = ?3",
            params![now, message, source_id],
        )?;
        trim_scans(&tx, source_id)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(ScanFinish {
            scan_id,
            source_id: source_id as u64,
            status: ScanStatus::Failed,
            files_seen: files_seen as u64,
            files_marked_missing: 0,
            files_moved: 0,
            empty_scan_skipped: false,
        })
    }
}
