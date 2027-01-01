use crate::util::{
    bump_revision, image_kind_from_str, image_kind_str, invalid_column, media_ref_from_db,
    now_epoch_sec,
};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};
use velox_model::library::{
    ArtRef, EvictionResult, ImageInput, ImageKind, ImageRecord, MediaRef, SidecarFile,
};

pub(crate) const IMAGE_COLUMNS: &str =
    "id, owner_type, owner_id, kind, remote_url, local_path, width, \
    height, size_bytes, last_used_at_epoch_sec, user_generated, created_at_epoch_sec, source_id, \
    source_path, source_size_bytes, source_modified_at_epoch_sec, source_etag, covers_width";

pub(crate) fn image_from_row(row: &Row<'_>) -> rusqlite::Result<ImageRecord> {
    let id: i64 = row.get(0)?;
    let owner_type: String = row.get(1)?;
    let owner_id: i64 = row.get(2)?;
    let owner = media_ref_from_db(&owner_type, owner_id, 1)?;
    let kind_raw: String = row.get(3)?;
    let kind = image_kind_from_str(&kind_raw)
        .ok_or_else(|| invalid_column(3, format!("unknown image kind {kind_raw}")))?;
    let size_bytes: i64 = row.get(8)?;
    Ok(ImageRecord {
        id: id as u64,
        owner,
        kind,
        remote_url: row.get(4)?,
        local_path: row.get(5)?,
        width: row.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u32),
        height: row.get::<_, Option<i64>>(7)?.map(|v| v.max(0) as u32),
        size_bytes: size_bytes.max(0) as u64,
        last_used_at_epoch_sec: row.get(9)?,
        user_generated: row.get::<_, i64>(10)? != 0,
        created_at_epoch_sec: row.get(11)?,
        sidecar: match (
            row.get::<_, Option<i64>>(12)?,
            row.get::<_, Option<String>>(13)?,
        ) {
            (Some(source_id), Some(path)) => Some(SidecarFile {
                source_id: source_id as u64,
                path,
                size_bytes: row.get::<_, Option<i64>>(14)?.unwrap_or(0).max(0) as u64,
                modified_at_epoch_sec: row.get(15)?,
                etag: row.get(16)?,
            }),
            _ => None,
        },
        covers_width: row
            .get::<_, Option<i64>>(17)?
            .map(|v| v.clamp(0, i64::from(u32::MAX)) as u32),
    })
}

fn load_image(conn: &Connection, image_id: u64) -> Result<Option<ImageRecord>, StorageError> {
    let sql = format!("SELECT {IMAGE_COLUMNS} FROM images WHERE id = ?1");
    conn.query_row(&sql, params![image_id as i64], image_from_row)
        .optional()
        .map_err(StorageError::from)
}

fn validate_local_path(path: &str) -> Result<(), StorageError> {
    crate::util::validate_relative_path(path, false).map_err(|_| {
        StorageError::InvalidData(
            "local image path must be a relative path without parent segments".to_string(),
        )
    })
}

pub(crate) fn save_image_on(
    conn: &Connection,
    owner: MediaRef,
    input: &ImageInput,
    now: i64,
) -> Result<u64, StorageError> {
    if let Some(local_path) = &input.local_path {
        validate_local_path(local_path)?;
    }
    let user_generated = input.kind == ImageKind::PauseFrame;
    if user_generated && !matches!(owner, MediaRef::File(_)) {
        return Err(StorageError::InvalidData(
            "pause frames must be attached to a file".to_string(),
        ));
    }
    let last_used = input.last_used_at_epoch_sec.unwrap_or(now);
    let existing: Option<(i64, Option<String>)> = conn
        .query_row(
            "SELECT id, local_path FROM images
             WHERE owner_type = ?1 AND owner_id = ?2 AND kind = ?3
               AND remote_url IS ?4 AND source_id IS NULL
               AND (?4 IS NOT NULL OR local_path IS ?5)
             ORDER BY id ASC LIMIT 1",
            params![
                owner.owner_type(),
                owner.owner_id() as i64,
                image_kind_str(input.kind),
                input.remote_url,
                input.local_path,
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let image_id = if let Some((id, _)) = existing {
        conn.execute(
            "UPDATE images SET
                local_path = CASE WHEN ?1 IS NOT NULL THEN ?1 ELSE local_path END,
                width = CASE WHEN ?1 IS NOT NULL THEN ?2 ELSE width END,
                height = CASE WHEN ?1 IS NOT NULL THEN ?3 ELSE height END,
                size_bytes = CASE WHEN ?1 IS NOT NULL THEN ?4 ELSE size_bytes END,
                last_used_at_epoch_sec = ?5, user_generated = ?6
             WHERE id = ?7",
            params![
                input.local_path,
                input.width.map(|v| v as i64),
                input.height.map(|v| v as i64),
                input.size_bytes as i64,
                last_used,
                user_generated as i64,
                id,
            ],
        )?;
        id
    } else {
        conn.execute(
            "INSERT INTO images (
                owner_type, owner_id, kind, remote_url, local_path,
                width, height, size_bytes, last_used_at_epoch_sec,
                user_generated, created_at_epoch_sec
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                owner.owner_type(),
                owner.owner_id() as i64,
                image_kind_str(input.kind),
                input.remote_url,
                input.local_path,
                input.width.map(|v| v as i64),
                input.height.map(|v| v as i64),
                input.size_bytes as i64,
                last_used,
                user_generated as i64,
                now,
            ],
        )?;
        conn.last_insert_rowid()
    };
    Ok(image_id as u64)
}

pub(crate) fn replace_images_on(
    conn: &Connection,
    owner: MediaRef,
    images: &[ImageInput],
    now: i64,
) -> Result<(), StorageError> {
    let mut kinds: Vec<ImageKind> = Vec::new();
    for image in images {
        if image.kind != ImageKind::PauseFrame
            && image.remote_url.is_some()
            && !kinds.contains(&image.kind)
        {
            kinds.push(image.kind);
        }
    }
    for kind in kinds {
        let remotes: Vec<&str> = images
            .iter()
            .filter(|image| image.kind == kind)
            .filter_map(|image| image.remote_url.as_deref())
            .collect();
        let existing: Vec<(i64, Option<String>)> = {
            let mut stmt = conn.prepare(
                "SELECT id, remote_url FROM images
                 WHERE owner_type = ?1 AND owner_id = ?2 AND kind = ?3
                   AND user_generated = 0 AND remote_url IS NOT NULL",
            )?;
            let rows = stmt.query_map(
                params![
                    owner.owner_type(),
                    owner.owner_id() as i64,
                    image_kind_str(kind)
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        for (id, remote) in existing {
            let keep = remote
                .as_deref()
                .is_some_and(|value| remotes.contains(&value));
            if !keep {
                conn.execute("DELETE FROM images WHERE id = ?1", params![id])?;
            }
        }
    }
    for image in images {
        if image.kind == ImageKind::PauseFrame {
            continue;
        }
        save_image_on(conn, owner, image, now)?;
    }
    Ok(())
}

fn latest_played_file(conn: &Connection, owner: MediaRef) -> Result<Option<u64>, StorageError> {
    let row: Option<i64> = match owner {
        MediaRef::File(file_id) => return Ok(Some(file_id)),
        MediaRef::Movie(movie_id) => conn
            .query_row(
                "SELECT ps.file_id FROM movie_files mf
                 JOIN play_states ps ON ps.file_id = mf.file_id
                 WHERE mf.movie_id = ?1
                 ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                          ps.last_played_at_epoch_sec DESC,
                          ps.updated_at_epoch_sec DESC, ps.file_id DESC
                 LIMIT 1",
                params![movie_id as i64],
                |row| row.get(0),
            )
            .optional()?,
        MediaRef::Episode(episode_id) => conn
            .query_row(
                "SELECT ps.file_id FROM episode_files ef
                 JOIN play_states ps ON ps.file_id = ef.file_id
                 WHERE ef.episode_id = ?1
                 ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                          ps.last_played_at_epoch_sec DESC,
                          ps.updated_at_epoch_sec DESC, ps.file_id DESC
                 LIMIT 1",
                params![episode_id as i64],
                |row| row.get(0),
            )
            .optional()?,
        MediaRef::Show(show_id) => conn
            .query_row(
                "SELECT ps.file_id FROM episode_files ef
                 JOIN play_states ps ON ps.file_id = ef.file_id
                 WHERE ef.show_id = ?1
                 ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                          ps.last_played_at_epoch_sec DESC,
                          ps.updated_at_epoch_sec DESC, ps.file_id DESC
                 LIMIT 1",
                params![show_id as i64],
                |row| row.get(0),
            )
            .optional()?,
        MediaRef::Season(season_id) => conn
            .query_row(
                "SELECT ps.file_id FROM episodes e
                 JOIN episode_files ef ON ef.episode_id = e.id
                 JOIN play_states ps ON ps.file_id = ef.file_id
                 WHERE e.season_id = ?1
                 ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                          ps.last_played_at_epoch_sec DESC,
                          ps.updated_at_epoch_sec DESC, ps.file_id DESC
                 LIMIT 1",
                params![season_id as i64],
                |row| row.get(0),
            )
            .optional()?,
        MediaRef::Person(_) => None,
    };
    Ok(row.map(|value| value as u64))
}

pub(crate) fn load_pause_frame(
    conn: &Connection,
    owner: MediaRef,
) -> Result<Option<ImageRecord>, StorageError> {
    let Some(file_id) = latest_played_file(conn, owner)? else {
        return Ok(None);
    };
    let sql = format!(
        "SELECT {IMAGE_COLUMNS} FROM images
         WHERE owner_type = 'file' AND owner_id = ?1 AND kind = 'pause_frame'
         ORDER BY last_used_at_epoch_sec DESC, id DESC LIMIT 1"
    );
    conn.query_row(&sql, params![file_id as i64], image_from_row)
        .optional()
        .map_err(StorageError::from)
}

/// Loads the best image reference for each requested owner and kind.
///
/// Local images without a remote URL win, in their discovery order; ties use
/// the earliest created row.
pub(crate) fn load_art_refs(
    conn: &Connection,
    targets: &[(MediaRef, ImageKind)],
) -> Result<HashMap<(MediaRef, ImageKind), ArtRef>, StorageError> {
    let mut wanted: HashMap<&'static str, HashSet<u64>> = HashMap::new();
    for (owner, _) in targets {
        wanted
            .entry(owner.owner_type())
            .or_default()
            .insert(owner.owner_id());
    }
    let mut result: HashMap<(MediaRef, ImageKind), ArtRef> = HashMap::new();
    for (owner_type, ids) in wanted {
        let mut id_list: Vec<u64> = ids.into_iter().collect();
        id_list.sort_unstable();
        if id_list.is_empty() {
            continue;
        }
        let placeholders = (2..=id_list.len() + 1)
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id, owner_id, kind, remote_url, local_path, width, height
             FROM images
             WHERE owner_type = ?1 AND owner_id IN ({placeholders})
             ORDER BY owner_id ASC, kind ASC,
                      CASE WHEN remote_url IS NOT NULL THEN 1
                           WHEN sidecar_rank >= 1000 THEN 2 ELSE 0 END,
                      sidecar_rank ASC, created_at_epoch_sec ASC, id ASC"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(owner_type.to_string())];
        for id in &id_list {
            values.push(rusqlite::types::Value::Integer(*id as i64));
        }
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |row| {
            let id: i64 = row.get(0)?;
            let owner_id: i64 = row.get(1)?;
            let kind_raw: String = row.get(2)?;
            Ok((
                id as u64,
                owner_id as u64,
                kind_raw,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<i64>>(6)?,
            ))
        })?;
        for row in rows {
            let (id, owner_id, kind_raw, remote_url, local_path, width, height) = row?;
            let Some(kind) = image_kind_from_str(&kind_raw) else {
                continue;
            };
            let owner = media_ref_from_db(owner_type, owner_id as i64, 0)?;
            result.entry((owner, kind)).or_insert(ArtRef {
                image_id: id,
                local_path,
                remote_url,
                width: width.map(|v| v.max(0) as u32),
                height: height.map(|v| v.max(0) as u32),
            });
        }
    }
    Ok(result)
}

impl VeloxDatabase {
    /// Inserts or updates a cached image entry for an owner.
    ///
    /// Images are identified by owner, kind and remote URL. Pause frames must
    /// be saved through [`Self::save_pause_frame`]. Local paths must be
    /// relative and must not contain `..`.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn save_image(
        &self,
        owner: MediaRef,
        input: &ImageInput,
    ) -> Result<ImageRecord, StorageError> {
        if input.kind == ImageKind::PauseFrame {
            return Err(StorageError::InvalidData(
                "pause frames must be saved with save_pause_frame".to_string(),
            ));
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let previous_local: Option<String> = if input.local_path.is_some() {
            tx.query_row(
                "SELECT local_path FROM images
                 WHERE owner_type = ?1 AND owner_id = ?2 AND kind = ?3
                   AND remote_url IS ?4
                   AND (?4 IS NOT NULL OR local_path IS ?5)
                 ORDER BY id ASC LIMIT 1",
                params![
                    owner.owner_type(),
                    owner.owner_id() as i64,
                    image_kind_str(input.kind),
                    input.remote_url,
                    input.local_path,
                ],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
        } else {
            None
        };
        let existed_before: bool = tx.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM images
                WHERE owner_type = ?1 AND owner_id = ?2 AND kind = ?3
                  AND remote_url IS ?4
                  AND (?4 IS NOT NULL OR local_path IS ?5)
             )",
            params![
                owner.owner_type(),
                owner.owner_id() as i64,
                image_kind_str(input.kind),
                input.remote_url,
                input.local_path,
            ],
            |row| row.get::<_, i64>(0),
        )? != 0;
        let image_id = save_image_on(&tx, owner, input, now)?;
        let local_added = input.local_path.is_some() && previous_local.is_none();
        if !existed_before || local_added {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        load_image(&conn, image_id)?.ok_or(StorageError::NotFound {
            entity: "image",
            id: image_id,
        })
    }

    /// Saves the single pause frame for a file and returns the previous local
    /// path that should be deleted by the caller, if it differs from the new
    /// path.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn save_pause_frame(
        &self,
        file_id: u64,
        local_path: &str,
        width: Option<u32>,
        height: Option<u32>,
        size_bytes: u64,
    ) -> Result<Option<String>, StorageError> {
        validate_local_path(local_path)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let old_paths: Vec<Option<String>> = {
            let mut stmt = tx.prepare(
                "SELECT local_path FROM images
                 WHERE owner_type = 'file' AND owner_id = ?1 AND kind = 'pause_frame'
                 ORDER BY id ASC",
            )?;
            let rows = stmt.query_map(params![file_id as i64], |row| row.get(0))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        let file_exists: i64 = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM files WHERE id = ?1)",
            params![file_id as i64],
            |row| row.get(0),
        )?;
        if file_exists == 0 {
            return Err(StorageError::NotFound {
                entity: "file",
                id: file_id,
            });
        }
        tx.execute(
            "DELETE FROM images
             WHERE owner_type = 'file' AND owner_id = ?1 AND kind = 'pause_frame'",
            params![file_id as i64],
        )?;
        let now = now_epoch_sec();
        let input = ImageInput {
            kind: ImageKind::PauseFrame,
            remote_url: None,
            local_path: Some(local_path.to_string()),
            width,
            height,
            size_bytes,
            last_used_at_epoch_sec: Some(now),
        };
        save_image_on(&tx, MediaRef::File(file_id), &input, now)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(old_paths
            .into_iter()
            .flatten()
            .find(|path| path != local_path))
    }

    /// Removes pause frames for finished or unstarted files and keeps only the
    /// most recent `max` remaining pause frames. Returns local paths that the
    /// caller should delete from disk.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn prune_pause_frames(&self, max: usize) -> Result<Vec<String>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        struct PauseRow {
            id: u64,
            local_path: Option<String>,
            position_ms: Option<u64>,
            duration_ms: Option<u64>,
            watched: bool,
        }
        let rows: Vec<PauseRow> = {
            let mut stmt = tx.prepare(
                "SELECT i.id, i.local_path, ps.position_ms, ps.duration_ms, ps.watched
                 FROM images i
                 LEFT JOIN play_states ps ON ps.file_id = i.owner_id
                 WHERE i.owner_type = 'file' AND i.kind = 'pause_frame'
                 ORDER BY i.last_used_at_epoch_sec DESC, i.id DESC",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok(PauseRow {
                    id: row.get::<_, i64>(0)? as u64,
                    local_path: row.get(1)?,
                    position_ms: row.get::<_, Option<i64>>(2)?.map(|v| v.max(0) as u64),
                    duration_ms: row.get::<_, Option<i64>>(3)?.map(|v| v.max(0) as u64),
                    watched: row.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0,
                })
            })?;
            let mut list = Vec::new();
            for row in mapped {
                list.push(row?);
            }
            list
        };
        let mut kept = 0usize;
        let mut delete_ids = Vec::new();
        let mut paths = Vec::new();
        for row in rows {
            let has_progress = row.position_ms.is_some_and(|position| position > 0);
            let finished = row.watched
                || row
                    .position_ms
                    .zip(row.duration_ms)
                    .is_some_and(|(position, duration)| {
                        duration > 0
                            && position.saturating_mul(100)
                                >= duration.saturating_mul(velox_model::library::WATCHED_PERCENT)
                    });
            let keep = has_progress && !finished && kept < max;
            if keep {
                kept += 1;
            } else {
                delete_ids.push(row.id);
                if let Some(path) = row.local_path {
                    paths.push(path);
                }
            }
        }
        for id in &delete_ids {
            tx.execute("DELETE FROM images WHERE id = ?1", params![*id as i64])?;
        }
        if !delete_ids.is_empty() {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(paths)
    }

    /// Returns the most recent pause frame for an owner. For movies, episodes,
    /// shows and seasons this resolves to the file that was played most
    /// recently; callers like continue watching can pass `MediaRef::File`.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_pause_frame(&self, owner: MediaRef) -> Result<Option<ImageRecord>, StorageError> {
        let conn = self.read_conn()?;
        load_pause_frame(&conn, owner)
    }

    /// Convenience wrapper for a movie pause frame (latest played file).
    pub fn get_movie_pause_frame(
        &self,
        movie_id: u64,
    ) -> Result<Option<ImageRecord>, StorageError> {
        self.get_pause_frame(MediaRef::Movie(movie_id))
    }

    /// Convenience wrapper for an episode pause frame (latest played file).
    pub fn get_episode_pause_frame(
        &self,
        episode_id: u64,
    ) -> Result<Option<ImageRecord>, StorageError> {
        self.get_pause_frame(MediaRef::Episode(episode_id))
    }

    /// Convenience wrapper for a show pause frame (latest played file).
    pub fn get_show_pause_frame(&self, show_id: u64) -> Result<Option<ImageRecord>, StorageError> {
        self.get_pause_frame(MediaRef::Show(show_id))
    }

    /// Convenience wrapper for a file pause frame.
    pub fn get_file_pause_frame(&self, file_id: u64) -> Result<Option<ImageRecord>, StorageError> {
        self.get_pause_frame(MediaRef::File(file_id))
    }

    /// Reads one cached image entry.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_image(&self, image_id: u64) -> Result<Option<ImageRecord>, StorageError> {
        let conn = self.read_conn()?;
        load_image(&conn, image_id)
    }

    /// Lists cached images for an owner ordered by kind and id.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_images(&self, owner: MediaRef) -> Result<Vec<ImageRecord>, StorageError> {
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {IMAGE_COLUMNS} FROM images
             WHERE owner_type = ?1 AND owner_id = ?2 ORDER BY kind ASC, id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![owner.owner_type(), owner.owner_id() as i64],
            image_from_row,
        )?;
        let mut images = Vec::new();
        for row in rows {
            images.push(row?);
        }
        Ok(images)
    }

    /// Lists all local image file paths still referenced by cache entries.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_local_image_paths(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT local_path FROM images
             WHERE local_path IS NOT NULL ORDER BY local_path ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        let mut paths = Vec::new();
        for row in rows {
            paths.push(row?);
        }
        Ok(paths)
    }

    /// Updates an image's last-used timestamp.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn touch_image(&self, image_id: u64, now_epoch_sec: i64) -> Result<bool, StorageError> {
        let conn = self.write_conn()?;
        let changed = conn.execute(
            "UPDATE images SET last_used_at_epoch_sec = ?1 WHERE id = ?2 AND last_used_at_epoch_sec != ?1",
            params![now_epoch_sec, image_id as i64],
        )?;
        Ok(changed > 0)
    }

    /// Evicts least-recently-used local images until evictable cached size is
    /// at or below `max_total_bytes`.
    ///
    /// Eviction clears only the local path and byte size; records and remote
    /// URLs stay so images can be downloaded again. User-generated pause frames
    /// and entries without local files do not count toward the limit and are
    /// not evicted. Returned records hold the previous local path and size for
    /// cache cleanup.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn evict_images(&self, max_total_bytes: u64) -> Result<EvictionResult, StorageError> {
        self.evict_images_keeping(max_total_bytes, &HashSet::new())
    }

    /// Like [`Self::evict_images`], but files listed in `keep` stay, while
    /// still counting toward the total.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn evict_images_keeping(
        &self,
        max_total_bytes: u64,
        keep: &HashSet<String>,
    ) -> Result<EvictionResult, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        struct Row {
            record: ImageRecord,
            evictable: bool,
        }
        let sql = format!(
            "SELECT {IMAGE_COLUMNS},
                 (remote_url IS NOT NULL OR source_id IS NOT NULL) AND user_generated = 0
             FROM images WHERE local_path IS NOT NULL
             ORDER BY last_used_at_epoch_sec ASC, id ASC"
        );
        let rows: Vec<Row> = {
            let mut stmt = tx.prepare(&sql)?;
            let mapped = stmt.query_map([], |row| {
                Ok(Row {
                    record: image_from_row(row)?,
                    evictable: row.get::<_, i64>(18)? != 0,
                })
            })?;
            let mut list = Vec::new();
            for row in mapped {
                list.push(row?);
            }
            list
        };
        let mut groups: std::collections::BTreeMap<String, Vec<Row>> =
            std::collections::BTreeMap::new();
        for row in rows {
            if let Some(path) = row.record.local_path.clone() {
                groups.entry(path).or_default().push(row);
            }
        }
        struct Group {
            path: String,
            size: u64,
            last_used: i64,
            first_id: u64,
            records: Vec<Row>,
        }
        let mut evictable_groups: Vec<Group> = Vec::new();
        for (path, records) in groups {
            if !records.iter().all(|row| row.evictable) {
                continue;
            }
            let size = records
                .iter()
                .map(|row| row.record.size_bytes)
                .max()
                .unwrap_or(0);
            let last_used = records
                .iter()
                .map(|row| row.record.last_used_at_epoch_sec)
                .max()
                .unwrap_or(0);
            let first_id = records.iter().map(|row| row.record.id).min().unwrap_or(0);
            evictable_groups.push(Group {
                path,
                size,
                last_used,
                first_id,
                records,
            });
        }
        evictable_groups.sort_by_key(|group| (group.last_used, group.first_id));
        let mut total: i64 = evictable_groups.iter().map(|group| group.size as i64).sum();
        let limit = if max_total_bytes >= i64::MAX as u64 {
            i64::MAX
        } else {
            max_total_bytes as i64
        };
        let mut evicted = Vec::new();
        for group in evictable_groups {
            if total <= limit {
                break;
            }
            if keep.contains(&group.path) {
                continue;
            }
            let record = group
                .records
                .iter()
                .max_by_key(|row| row.record.size_bytes)
                .map(|row| row.record.clone());
            let mut stmt = tx.prepare(
                "UPDATE images SET local_path = NULL, size_bytes = 0, covers_width = NULL
                 WHERE id = ?1",
            )?;
            for row in &group.records {
                stmt.execute(params![row.record.id as i64])?;
            }
            drop(stmt);
            let still_referenced: i64 = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM images WHERE local_path = ?1)",
                params![group.path],
                |row| row.get(0),
            )?;
            total -= group.size as i64;
            if total < 0 {
                total = 0;
            }
            if still_referenced == 0 {
                if let Some(record) = record {
                    evicted.push(record);
                }
            }
        }
        let evicted_bytes = evicted.iter().map(|image| image.size_bytes).sum();
        tx.commit()?;
        Ok(EvictionResult {
            evicted,
            evicted_bytes,
            remaining_bytes: total.max(0) as u64,
        })
    }
}
