use super::*;

impl VeloxDatabase {
    /// Creates a media source and its folder rules in one transaction.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn create_source_with_library_folders(
        &self,
        input: &SourceInput,
        rules: &[velox_model::library::LibraryFolderRule],
    ) -> Result<Source, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let source = insert_source_tx(&tx, input, Some(rules))?;
        tx.commit()?;
        Ok(source)
    }

    /// Creates a media source and returns it.
    ///
    /// A previously removed source with the same kind and address is restored
    /// in place, keeping its id while taking the new name, options and
    /// credential reference.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn create_source(&self, input: &SourceInput) -> Result<Source, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let source = insert_source_tx(&tx, input, None)?;
        tx.commit()?;
        Ok(source)
    }

    /// Reads one active source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_source(&self, source_id: u64) -> Result<Option<Source>, StorageError> {
        let conn = self.read_conn()?;
        load_source(&conn, source_id)
    }

    /// Updates a source's user-editable fields and returns the stored source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn update_source(
        &self,
        source_id: u64,
        input: &SourceInput,
    ) -> Result<Source, StorageError> {
        validate_source_input(input)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let duplicate: Option<i64> = tx
            .query_row(
                "SELECT id FROM sources
                 WHERE kind = ?1 AND address = ?2 AND removed_at_epoch_sec IS NULL
                   AND id != ?3
                 ORDER BY id ASC LIMIT 1",
                params![source_kind_str(input.kind), input.address, source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = duplicate {
            return Err(StorageError::DuplicateSource { id: id as u64 });
        }
        let old: Option<(String, String, String, String, Option<String>)> = tx
            .query_row(
                "SELECT kind, name, address, options, credential_ref FROM sources
                 WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                params![source_id as i64],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some(old) = old else {
            return Err(StorageError::NotFound {
                entity: "source",
                id: source_id,
            });
        };
        let kind_value = source_kind_str(input.kind);
        let unchanged = old.0 == kind_value
            && old.1 == input.name
            && old.2 == input.address
            && old.3 == input.options
            && old.4 == input.credential_ref;
        if !unchanged {
            tx.execute(
                "UPDATE sources SET
                    kind = ?1, name = ?2, address = ?3, options = ?4,
                    credential_ref = ?5
                 WHERE id = ?6",
                params![
                    kind_value,
                    input.name,
                    input.address,
                    input.options,
                    input.credential_ref,
                    source_id as i64,
                ],
            )?;
            bump_revision(&tx)?;
        }
        let source = load_source(&tx, source_id)?.ok_or(StorageError::NotFound {
            entity: "source",
            id: source_id,
        })?;
        tx.commit()?;
        Ok(source)
    }

    /// Removes a source without touching files, links or playback progress.
    ///
    /// Clears the stored credential reference, cancels running scans and
    /// returns the removed source information, including the previous
    /// credential reference when one existed.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn remove_source(&self, source_id: u64) -> Result<Option<RemovedSource>, StorageError> {
        self.remove_source_as(source_id, false)
    }

    /// Removes a source another device removed, without recording a change.
    pub fn remove_synced_source(
        &self,
        source_id: u64,
    ) -> Result<Option<RemovedSource>, StorageError> {
        self.remove_source_as(source_id, true)
    }

    fn remove_source_as(
        &self,
        source_id: u64,
        synced: bool,
    ) -> Result<Option<RemovedSource>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let old_credential: Option<Option<String>> = tx
            .query_row(
                "SELECT credential_ref FROM sources
                 WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                params![source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        let Some(old_credential) = old_credential else {
            return Ok(None);
        };
        let now = now_epoch_sec();
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id IN (
                SELECT id FROM scans
                WHERE source_id = ?1 AND status = 'in_progress'
            )",
            params![source_id as i64],
        )?;
        tx.execute(
            "UPDATE scans
             SET status = 'interrupted', finished_at_epoch_sec = ?1
             WHERE source_id = ?2 AND status = 'in_progress'",
            params![now, source_id as i64],
        )?;
        tx.execute(
            "DELETE FROM folder_attachments WHERE source_id = ?1",
            params![source_id as i64],
        )?;
        tx.execute(
            "DELETE FROM images WHERE source_id = ?1",
            params![source_id as i64],
        )?;
        crate::media::revert_server_metadata(&tx, source_id)?;
        let mark = || -> Result<(), StorageError> {
            tx.execute(
                "UPDATE sources
                 SET removed_at_epoch_sec = ?1, credential_ref = NULL
                 WHERE id = ?2 AND removed_at_epoch_sec IS NULL",
                params![now, source_id as i64],
            )?;
            Ok(())
        };
        if synced {
            crate::sync::muted(&tx, mark)?;
        } else {
            mark()?;
        }
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(Some(RemovedSource {
            credential_ref: old_credential,
        }))
    }

    /// Permanently deletes a removed source, its files, links, progress and
    /// any media entries left without files. Returns false when the source no
    /// longer exists.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn purge_source(&self, source_id: u64) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let removed: Option<Option<i64>> = tx
            .query_row(
                "SELECT removed_at_epoch_sec FROM sources WHERE id = ?1",
                params![source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        let Some(removed_at) = removed else {
            return Ok(false);
        };
        if removed_at.is_none() {
            return Err(StorageError::InvalidState(format!(
                "source {source_id} must be removed before purging"
            )));
        }
        tx.execute(
            "DELETE FROM sources WHERE id = ?1",
            params![source_id as i64],
        )?;
        let orphan_movies: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM movies m
                 WHERE NOT EXISTS (SELECT 1 FROM movie_files mf WHERE mf.movie_id = m.id)",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            ids
        };
        let orphan_shows: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM shows s
                 WHERE NOT EXISTS (
                     SELECT 1 FROM episodes e
                     JOIN episode_files ef ON ef.episode_id = e.id
                     WHERE e.show_id = s.id
                 )",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            ids
        };
        // The titles may still be on other devices, so this is not recorded.
        crate::sync::muted(&tx, || {
            for movie_id in &orphan_movies {
                tx.execute(
                    "DELETE FROM track_choices WHERE scope_id = ?1",
                    params![format!("movie:{movie_id}")],
                )?;
            }
            for show_id in &orphan_shows {
                tx.execute(
                    "DELETE FROM track_choices WHERE scope_id = ?1",
                    params![format!("show:{show_id}")],
                )?;
            }
            Ok(())
        })?;
        tx.execute(
            "DELETE FROM movies WHERE id IN (
                SELECT m.id FROM movies m
                WHERE NOT EXISTS (SELECT 1 FROM movie_files mf WHERE mf.movie_id = m.id)
            )",
            [],
        )?;
        tx.execute(
            "DELETE FROM episodes WHERE id IN (
                SELECT e.id FROM episodes e
                WHERE NOT EXISTS (SELECT 1 FROM episode_files ef WHERE ef.episode_id = e.id)
            )",
            [],
        )?;
        tx.execute(
            "DELETE FROM shows WHERE id IN (
                SELECT s.id FROM shows s
                WHERE NOT EXISTS (SELECT 1 FROM episodes e WHERE e.show_id = s.id)
            )",
            [],
        )?;
        tx.execute(
            "DELETE FROM seasons WHERE NOT EXISTS (
                SELECT 1 FROM episodes e WHERE e.season_id = seasons.id
            )",
            [],
        )?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(true)
    }

    /// Records that a scan of the whole source has finished, listing and
    /// recognizing both. Only the first time is kept. The mark lives as long
    /// as the source's titles: removing keeps it, purging deletes it.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn record_first_full_scan(&self, source_id: u64) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "UPDATE sources SET first_full_scan_at_epoch_sec = ?1
             WHERE id = ?2 AND removed_at_epoch_sec IS NULL
               AND first_full_scan_at_epoch_sec IS NULL",
            params![now_epoch_sec(), source_id as i64],
        )?;
        Ok(())
    }

    /// Updates the persisted last-connected timestamp for an active source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_source_last_connected_at(
        &self,
        source_id: u64,
        epoch_sec: i64,
    ) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "UPDATE sources SET last_connected_at_epoch_sec = ?1
             WHERE id = ?2 AND removed_at_epoch_sec IS NULL",
            params![epoch_sec, source_id as i64],
        )?;
        Ok(())
    }

    /// Lists credential references still referenced by active sources.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_active_credential_refs(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT credential_ref FROM sources
             WHERE removed_at_epoch_sec IS NULL AND credential_ref IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut refs = Vec::new();
        for row in rows {
            refs.push(row?);
        }
        Ok(refs)
    }

    /// Finds an active source by kind and canonical address.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn find_active_source_by_address(
        &self,
        kind: SourceKind,
        address: &str,
    ) -> Result<Option<Source>, StorageError> {
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {SOURCE_COLUMNS} FROM sources
             WHERE kind = ?1 AND address = ?2 AND removed_at_epoch_sec IS NULL
             ORDER BY id ASC LIMIT 1"
        );
        conn.query_row(
            &sql,
            params![source_kind_str(kind), address],
            source_from_row,
        )
        .optional()
        .map_err(StorageError::from)
    }

    /// Lists active sources ordered by explicit sort order, then id.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_sources(&self) -> Result<Vec<Source>, StorageError> {
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {SOURCE_COLUMNS} FROM sources
             WHERE removed_at_epoch_sec IS NULL
             ORDER BY sort_order ASC, id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], source_from_row)?;
        let mut sources = Vec::new();
        for row in rows {
            sources.push(row?);
        }
        Ok(sources)
    }

    /// Puts the listed active source ids first in the given order and keeps
    /// remaining active sources after them in their previous order.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn reorder_sources(&self, ordered_ids: &[u64]) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let existing: Vec<u64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM sources
                 WHERE removed_at_epoch_sec IS NULL
                 ORDER BY sort_order ASC, id ASC",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row? as u64);
            }
            ids
        };
        let existing_set: HashSet<u64> = existing.iter().copied().collect();
        let mut seen = HashSet::new();
        let mut final_order = Vec::with_capacity(existing.len());
        for id in ordered_ids {
            if existing_set.contains(id) && seen.insert(*id) {
                final_order.push(*id);
            }
        }
        for id in &existing {
            if seen.insert(*id) {
                final_order.push(*id);
            }
        }
        if final_order != existing {
            let mut stmt = tx.prepare(
                "UPDATE sources SET sort_order = ?1
                 WHERE id = ?2 AND removed_at_epoch_sec IS NULL",
            )?;
            for (index, id) in final_order.iter().enumerate() {
                stmt.execute(params![index as i64, *id as i64])?;
            }
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Marks an active source available or unavailable without running a scan.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_source_available(
        &self,
        source_id: u64,
        available: bool,
    ) -> Result<bool, StorageError> {
        let conn = self.write_conn()?;
        let changed = conn.execute(
            "UPDATE sources SET available = ?1
             WHERE id = ?2 AND removed_at_epoch_sec IS NULL AND available != ?1",
            params![available as i64, source_id as i64],
        )?;
        if changed > 0 {
            bump_revision(&conn)?;
        }
        Ok(changed > 0)
    }

    /// Registers a file by source and locator without scanning it.
    ///
    /// Registered files are outside the media library until a scan adds them.
    /// They are not marked missing by scans until a scan has actually seen
    /// them. Returns the file id, creating a placeholder if needed.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn register_file(&self, source_id: u64, locator: &str) -> Result<u64, StorageError> {
        self.register_file_with_facts(source_id, locator, 0, None)
    }

    /// The id of a known file, whether or not a scan has added it.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn find_file(&self, source_id: u64, locator: &str) -> Result<Option<u64>, StorageError> {
        let id: Option<i64> = self
            .read_conn()?
            .query_row(
                "SELECT id FROM files WHERE source_id = ?1 AND locator = ?2",
                params![source_id as i64, locator],
                |row| row.get(0),
            )
            .optional()?;
        Ok(id.map(|id| id as u64))
    }

    /// Like [`VeloxDatabase::register_file`], recording the size and
    /// modification time of a new placeholder. A known file is left as it is.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn register_file_with_facts(
        &self,
        source_id: u64,
        locator: &str,
        size_bytes: u64,
        modified_at_epoch_sec: Option<i64>,
    ) -> Result<u64, StorageError> {
        validate_relative_path(locator, false)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        require_source(&tx, source_id)?;
        let file_id = register_file_on(&tx, source_id, locator, size_bytes, modified_at_epoch_sec)?;
        tx.commit()?;
        Ok(file_id)
    }
}
