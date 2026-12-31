use crate::util::{bump_revision, now_epoch_sec};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use velox_model::library::{
    ItemProgress, PlayState, ResumePosition, WatchedChange, WatchedFileState, WATCHED_PERCENT,
};
use velox_model::TrackPreference;

fn parse_play_state_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PlayState> {
    let file_id: i64 = row.get(0)?;
    let position: i64 = row.get(1)?;
    let duration: i64 = row.get(2)?;
    let watched: i64 = row.get(3)?;
    Ok(PlayState {
        file_id: file_id as u64,
        position_ms: position.max(0) as u64,
        duration_ms: duration.max(0) as u64,
        watched: watched != 0,
        last_played_at_epoch_sec: row.get(4)?,
        updated_at_epoch_sec: row.get(5)?,
    })
}

fn parse_item_progress_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ItemProgress> {
    let file_id: i64 = row.get(0)?;
    let position: i64 = row.get(1)?;
    let duration: i64 = row.get(2)?;
    let watched: i64 = row.get(3)?;
    Ok(ItemProgress {
        file_id: file_id as u64,
        position_ms: position.max(0) as u64,
        duration_ms: duration.max(0) as u64,
        watched: watched != 0,
        last_played_at_epoch_sec: row.get(4)?,
    })
}

pub(crate) fn load_play_state(
    conn: &Connection,
    file_id: u64,
) -> Result<Option<PlayState>, StorageError> {
    conn.query_row(
        "SELECT file_id, position_ms, duration_ms, watched,
                last_played_at_epoch_sec, updated_at_epoch_sec
         FROM play_states WHERE file_id = ?1",
        params![file_id as i64],
        parse_play_state_row,
    )
    .optional()
    .map_err(StorageError::from)
}

pub(crate) fn load_movie_progress(
    conn: &Connection,
    movie_id: u64,
) -> Result<Option<ItemProgress>, StorageError> {
    conn.query_row(
        "SELECT file_id, position_ms, duration_ms, watched, last_played_at_epoch_sec
         FROM movie_play WHERE movie_id = ?1",
        params![movie_id as i64],
        parse_item_progress_row,
    )
    .optional()
    .map_err(StorageError::from)
}

pub(crate) fn load_episode_progress(
    conn: &Connection,
    episode_id: u64,
) -> Result<Option<ItemProgress>, StorageError> {
    conn.query_row(
        "SELECT file_id, position_ms, duration_ms, watched, last_played_at_epoch_sec
         FROM episode_play WHERE episode_id = ?1",
        params![episode_id as i64],
        parse_item_progress_row,
    )
    .optional()
    .map_err(StorageError::from)
}

pub(crate) fn load_show_episode_progress(
    conn: &Connection,
    show_id: u64,
) -> Result<HashMap<u64, ItemProgress>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT ep.episode_id, ep.file_id, ep.position_ms, ep.duration_ms,
                ep.watched, ep.last_played_at_epoch_sec
         FROM episode_play ep
         JOIN episodes e ON e.id = ep.episode_id
         WHERE e.show_id = ?1",
    )?;
    let rows = stmt.query_map(params![show_id as i64], |row| {
        let episode_id: i64 = row.get(0)?;
        let progress = ItemProgress {
            file_id: row.get::<_, i64>(1)? as u64,
            position_ms: row.get::<_, i64>(2)?.max(0) as u64,
            duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
            watched: row.get::<_, i64>(4)? != 0,
            last_played_at_epoch_sec: row.get(5)?,
        };
        Ok((episode_id as u64, progress))
    })?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, progress) = row?;
        map.insert(id, progress);
    }
    Ok(map)
}

pub(crate) fn mark_files(
    conn: &Connection,
    file_ids: &[u64],
    watched: bool,
    now: i64,
) -> Result<WatchedChange, StorageError> {
    let mut previous = Vec::with_capacity(file_ids.len());
    let mut seen: HashSet<u64> = HashSet::new();
    let mut changed_any = false;
    for file_id in file_ids {
        if !seen.insert(*file_id) {
            continue;
        }
        let exists: i64 = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM files WHERE id = ?1)",
            params![*file_id as i64],
            |row| row.get(0),
        )?;
        if exists == 0 {
            continue;
        }
        let old = load_play_state(conn, *file_id)?;
        previous.push(WatchedFileState {
            file_id: *file_id,
            state: old.clone(),
        });
        if watched {
            let sql = "INSERT INTO play_states (
                    file_id, position_ms, duration_ms, watched,
                    last_played_at_epoch_sec, updated_at_epoch_sec
                 )
                 SELECT f.id, 0, COALESCE(f.duration_ms, 0), 1, NULL, ?2
                 FROM files f WHERE f.id = ?1
                 ON CONFLICT(file_id) DO UPDATE SET
                    position_ms = 0,
                    duration_ms = CASE
                        WHEN play_states.duration_ms > 0 THEN play_states.duration_ms
                        ELSE COALESCE((SELECT duration_ms FROM files WHERE id = excluded.file_id), 0)
                    END,
                    watched = 1,
                    updated_at_epoch_sec = excluded.updated_at_epoch_sec";
            conn.execute(sql, params![*file_id as i64, now])?;
            let new = load_play_state(conn, *file_id)?;
            if old != new {
                changed_any = true;
            }
        } else if old.is_some() {
            conn.execute(
                "DELETE FROM play_states WHERE file_id = ?1",
                params![*file_id as i64],
            )?;
            changed_any = true;
        }
    }
    if changed_any {
        bump_revision(conn)?;
    }
    Ok(WatchedChange { previous })
}

fn files_for_movie(conn: &Connection, movie_id: u64) -> Result<Vec<u64>, StorageError> {
    let mut stmt =
        conn.prepare("SELECT file_id FROM movie_files WHERE movie_id = ?1 ORDER BY file_id ASC")?;
    let rows = stmt.query_map(params![movie_id as i64], |row| row.get::<_, i64>(0))?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row? as u64);
    }
    Ok(ids)
}

fn files_for_episode(conn: &Connection, episode_id: u64) -> Result<Vec<u64>, StorageError> {
    let mut stmt = conn
        .prepare("SELECT file_id FROM episode_files WHERE episode_id = ?1 ORDER BY file_id ASC")?;
    let rows = stmt.query_map(params![episode_id as i64], |row| row.get::<_, i64>(0))?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row? as u64);
    }
    Ok(ids)
}

fn files_for_season(
    conn: &Connection,
    show_id: u64,
    season_number: u32,
) -> Result<Vec<u64>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT ef.file_id
         FROM episodes e
         JOIN episode_files ef ON ef.episode_id = e.id
         WHERE e.show_id = ?1 AND e.season_number = ?2
         ORDER BY ef.file_id ASC",
    )?;
    let rows = stmt.query_map(params![show_id as i64, season_number as i64], |row| {
        row.get::<_, i64>(0)
    })?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row? as u64);
    }
    Ok(ids)
}

fn files_for_show(conn: &Connection, show_id: u64) -> Result<Vec<u64>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT ef.file_id
         FROM episodes e
         JOIN episode_files ef ON ef.episode_id = e.id
         WHERE e.show_id = ?1
         ORDER BY ef.file_id ASC",
    )?;
    let rows = stmt.query_map(params![show_id as i64], |row| row.get::<_, i64>(0))?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row? as u64);
    }
    Ok(ids)
}

pub(crate) fn save_play_state_sql() -> String {
    format!(
        "INSERT INTO play_states (
            file_id, position_ms, duration_ms, watched,
            last_played_at_epoch_sec, updated_at_epoch_sec
         )
         SELECT f.id,
            CASE WHEN ?5 != 0 THEN 0 ELSE ?2 END,
            ?3,
            CASE WHEN ?5 != 0 THEN 1
                 WHEN ?3 > 0 AND ?2 * 100 >= ?3 * {WATCHED_PERCENT} THEN 1
                 ELSE 0 END,
            ?4, ?4
         FROM files f WHERE f.id = ?1
         ON CONFLICT(file_id) DO UPDATE SET
            position_ms = excluded.position_ms,
            duration_ms = CASE
                WHEN excluded.duration_ms > 0 THEN excluded.duration_ms
                ELSE play_states.duration_ms
            END,
            watched = CASE
                WHEN ?5 != 0 THEN 1
                WHEN play_states.watched != 0 THEN 1
                WHEN (CASE WHEN excluded.duration_ms > 0
                           THEN excluded.duration_ms
                           ELSE play_states.duration_ms END) > 0
                 AND excluded.position_ms * 100 >=
                     (CASE WHEN excluded.duration_ms > 0
                           THEN excluded.duration_ms
                           ELSE play_states.duration_ms END) * {WATCHED_PERCENT}
                THEN 1
                ELSE 0
            END,
            last_played_at_epoch_sec = excluded.last_played_at_epoch_sec,
            updated_at_epoch_sec = excluded.updated_at_epoch_sec",
        WATCHED_PERCENT = WATCHED_PERCENT,
    )
}

pub(crate) fn resume_position_on(
    conn: &Connection,
    file_id: u64,
) -> Result<Option<ResumePosition>, StorageError> {
    let file_exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    if file_exists.is_none() {
        return Ok(None);
    }
    let movie_id: Option<i64> = conn
        .query_row(
            "SELECT movie_id FROM movie_files WHERE file_id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    let recent: Option<PlayState> = if let Some(movie_id) = movie_id {
        conn.query_row(
            "SELECT ps.file_id, ps.position_ms, ps.duration_ms, ps.watched,
                        ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
                 FROM movie_files mf
                 JOIN play_states ps ON ps.file_id = mf.file_id
                 WHERE mf.movie_id = ?1
                   AND mf.part IS (SELECT part FROM movie_files WHERE file_id = ?2 AND movie_id = ?1)
                 ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                          ps.last_played_at_epoch_sec DESC,
                          ps.updated_at_epoch_sec DESC,
                          ps.file_id DESC
                 LIMIT 1",
            params![movie_id, file_id as i64],
            parse_play_state_row,
        )
        .optional()?
    } else {
        let has_episodes: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM episode_files WHERE file_id = ?1)",
            params![file_id as i64],
            |row| row.get::<_, i64>(0),
        )? != 0;
        if has_episodes {
            conn.query_row(
                "SELECT ps.file_id, ps.position_ms, ps.duration_ms, ps.watched,
                            ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
                     FROM play_states ps
                     WHERE ps.file_id IN (
                           SELECT other.file_id
                           FROM episode_files mine
                           JOIN episode_files other ON other.episode_id = mine.episode_id
                           WHERE mine.file_id = ?1
                       )
                       AND NOT EXISTS (
                           SELECT 1 FROM episode_files a
                           WHERE a.file_id = ps.file_id
                             AND a.episode_id NOT IN (
                                 SELECT episode_id FROM episode_files WHERE file_id = ?1
                             )
                       )
                       AND NOT EXISTS (
                           SELECT 1 FROM episode_files b
                           WHERE b.file_id = ?1
                             AND b.episode_id NOT IN (
                                 SELECT episode_id FROM episode_files WHERE file_id = ps.file_id
                             )
                       )
                     ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                              ps.last_played_at_epoch_sec DESC,
                              ps.updated_at_epoch_sec DESC,
                              ps.file_id DESC
                     LIMIT 1",
                params![file_id as i64],
                parse_play_state_row,
            )
            .optional()?
        } else {
            load_play_state(conn, file_id)?
        }
    };
    let Some(recent) = recent else {
        return Ok(None);
    };
    if !recent.in_progress() {
        return Ok(None);
    }
    if recent.file_id == file_id {
        return Ok(Some(ResumePosition {
            position_ms: recent.position_ms,
            from_file_id: file_id,
        }));
    }
    let file_duration = |id: u64| -> Result<Option<u64>, StorageError> {
        let value: Option<i64> = conn
            .query_row(
                "SELECT duration_ms FROM files WHERE id = ?1",
                params![id as i64],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(value.filter(|v| *v > 0).map(|v| v as u64))
    };
    let recent_duration = if recent.duration_ms > 0 {
        Some(recent.duration_ms)
    } else {
        file_duration(recent.file_id)?
    };
    let own_state = load_play_state(conn, file_id)?;
    let own_duration = match own_state.as_ref().map(|s| s.duration_ms).filter(|v| *v > 0) {
        Some(value) => Some(value),
        None => file_duration(file_id)?,
    };
    if let (Some(left), Some(right)) = (recent_duration, own_duration) {
        if left.abs_diff(right) > 60_000 {
            return Ok(match own_state {
                Some(own) if own.in_progress() => Some(ResumePosition {
                    position_ms: own.position_ms,
                    from_file_id: file_id,
                }),
                _ => None,
            });
        }
    }
    Ok(Some(ResumePosition {
        position_ms: recent.position_ms,
        from_file_id: recent.file_id,
    }))
}

impl VeloxDatabase {
    /// Saves playback state for one file.
    ///
    /// Returns false when the file no longer exists. A zero duration keeps
    /// the previously stored duration. Once watched, later saves keep it
    /// watched. Reaching 90% marks the file watched. When `completed` is true
    /// the file is stored as watched at position 0 regardless of duration.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn save_play_state(
        &self,
        file_id: u64,
        position_ms: u64,
        duration_ms: u64,
        completed: bool,
        now: i64,
    ) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let old = load_play_state(&tx, file_id)?;
        let sql = save_play_state_sql();
        let changed = tx.execute(
            &sql,
            params![
                file_id as i64,
                position_ms.min(i64::MAX as u64) as i64,
                duration_ms.min(i64::MAX as u64) as i64,
                now,
                completed as i64,
            ],
        )?;
        if changed == 0 {
            tx.commit()?;
            return Ok(false);
        }
        let new = load_play_state(&tx, file_id)?;
        if old != new {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Reads stored playback state for one file.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_play_state(&self, file_id: u64) -> Result<Option<PlayState>, StorageError> {
        let conn = self.read_conn()?;
        load_play_state(&conn, file_id)
    }

    /// Alias for [`Self::get_play_state`].
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_file_progress(&self, file_id: u64) -> Result<Option<PlayState>, StorageError> {
        self.get_play_state(file_id)
    }

    /// Reads aggregated progress for a movie.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_movie_progress(&self, movie_id: u64) -> Result<Option<ItemProgress>, StorageError> {
        let conn = self.read_conn()?;
        load_movie_progress(&conn, movie_id)
    }

    /// Reads aggregated progress for an episode.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_episode_progress(
        &self,
        episode_id: u64,
    ) -> Result<Option<ItemProgress>, StorageError> {
        let conn = self.read_conn()?;
        load_episode_progress(&conn, episode_id)
    }

    /// Resolves where playback of the file should resume.
    ///
    /// Looks among files with the same ownership (same movie, or exactly the
    /// same set of episodes). A recent in-progress state is used unless the
    /// durations of the two files differ by more than 60 seconds, in which
    /// case the file's own state is used.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn resume_position(&self, file_id: u64) -> Result<Option<ResumePosition>, StorageError> {
        let conn = self.read_conn()?;
        resume_position_on(&conn, file_id)
    }

    /// Explicitly marks a file watched or clears its play state.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn mark_file_watched(
        &self,
        file_id: u64,
        watched: bool,
    ) -> Result<WatchedChange, StorageError> {
        self.mark_file_watched_at(file_id, watched, now_epoch_sec())
    }

    pub(crate) fn mark_file_watched_at(
        &self,
        file_id: u64,
        watched: bool,
        now: i64,
    ) -> Result<WatchedChange, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let change = mark_files(&tx, &[file_id], watched, now)?;
        tx.commit()?;
        Ok(change)
    }

    /// Explicitly marks all files of a movie watched or clears their states.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn mark_movie_watched(
        &self,
        movie_id: u64,
        watched: bool,
    ) -> Result<WatchedChange, StorageError> {
        self.mark_movie_watched_at(movie_id, watched, now_epoch_sec())
    }

    pub(crate) fn mark_movie_watched_at(
        &self,
        movie_id: u64,
        watched: bool,
        now: i64,
    ) -> Result<WatchedChange, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let files = files_for_movie(&tx, movie_id)?;
        let change = mark_files(&tx, &files, watched, now)?;
        tx.commit()?;
        Ok(change)
    }

    /// Explicitly marks all files of an episode watched or clears their states.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn mark_episode_watched(
        &self,
        episode_id: u64,
        watched: bool,
    ) -> Result<WatchedChange, StorageError> {
        self.mark_episode_watched_at(episode_id, watched, now_epoch_sec())
    }

    pub(crate) fn mark_episode_watched_at(
        &self,
        episode_id: u64,
        watched: bool,
        now: i64,
    ) -> Result<WatchedChange, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let files = files_for_episode(&tx, episode_id)?;
        let change = mark_files(&tx, &files, watched, now)?;
        tx.commit()?;
        Ok(change)
    }

    /// Explicitly marks all files of a season watched or clears their states.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn mark_season_watched(
        &self,
        show_id: u64,
        season_number: u32,
        watched: bool,
    ) -> Result<WatchedChange, StorageError> {
        self.mark_season_watched_at(show_id, season_number, watched, now_epoch_sec())
    }

    pub(crate) fn mark_season_watched_at(
        &self,
        show_id: u64,
        season_number: u32,
        watched: bool,
        now: i64,
    ) -> Result<WatchedChange, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let files = files_for_season(&tx, show_id, season_number)?;
        let change = mark_files(&tx, &files, watched, now)?;
        tx.commit()?;
        Ok(change)
    }

    /// Explicitly marks all files of a show watched or clears their states.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn mark_show_watched(
        &self,
        show_id: u64,
        watched: bool,
    ) -> Result<WatchedChange, StorageError> {
        self.mark_show_watched_at(show_id, watched, now_epoch_sec())
    }

    pub(crate) fn mark_show_watched_at(
        &self,
        show_id: u64,
        watched: bool,
        now: i64,
    ) -> Result<WatchedChange, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let files = files_for_show(&tx, show_id)?;
        let change = mark_files(&tx, &files, watched, now)?;
        tx.commit()?;
        Ok(change)
    }

    /// Marks regular episodes before the given episode as watched without
    /// touching the episode itself or episodes that are already watched.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn mark_episodes_before_watched(
        &self,
        show_id: u64,
        season_number: u32,
        episode_number: u32,
    ) -> Result<WatchedChange, StorageError> {
        let now = now_epoch_sec();
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let episode_ids: Vec<u64> = {
            let sql = format!(
                "SELECT e.id FROM episodes e
                 WHERE e.show_id = ?1
                   AND e.season_number != 0
                   AND (e.season_number < ?2
                        OR (e.season_number = ?2 AND e.episode_number < ?3))
                   AND EXISTS (SELECT 1 FROM episode_files ef WHERE ef.episode_id = e.id)
                   AND NOT EXISTS (
                       SELECT 1 FROM episode_files ef
                       JOIN play_states ps ON ps.file_id = ef.file_id
                       WHERE ef.episode_id = e.id
                         AND (ps.watched != 0
                              OR (ps.duration_ms > 0
                                  AND ps.position_ms * 100 >= ps.duration_ms * {WATCHED_PERCENT}))
                   )
                 ORDER BY e.season_number ASC, e.episode_number ASC, e.id ASC",
                WATCHED_PERCENT = WATCHED_PERCENT,
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map(
                params![show_id as i64, season_number as i64, episode_number as i64],
                |row| row.get::<_, i64>(0),
            )?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row? as u64);
            }
            ids
        };
        let mut file_ids = Vec::new();
        for episode_id in episode_ids {
            for file_id in files_for_episode(&tx, episode_id)? {
                if file_ids.contains(&file_id) {
                    continue;
                }
                let shared_with_target_or_later: i64 = tx.query_row(
                    "SELECT EXISTS (
                        SELECT 1 FROM episode_files ef
                        JOIN episodes e ON e.id = ef.episode_id
                        WHERE ef.file_id = ?1
                          AND e.show_id = ?2
                          AND (e.season_number > ?3
                               OR (e.season_number = ?3 AND e.episode_number >= ?4))
                    )",
                    params![
                        file_id as i64,
                        show_id as i64,
                        season_number as i64,
                        episode_number as i64,
                    ],
                    |row| row.get(0),
                )?;
                if shared_with_target_or_later == 0 {
                    file_ids.push(file_id);
                }
            }
        }
        let change = mark_files(&tx, &file_ids, true, now)?;
        tx.commit()?;
        Ok(change)
    }

    /// Restores the exact playback states recorded by a watched-mark method.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn undo_watched_change(&self, change: &WatchedChange) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let mut changed_any = false;
        for entry in &change.previous {
            let exists: i64 = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM files WHERE id = ?1)",
                params![entry.file_id as i64],
                |row| row.get(0),
            )?;
            if exists == 0 {
                continue;
            }
            let current = load_play_state(&tx, entry.file_id)?;
            match &entry.state {
                Some(state) => {
                    if current.as_ref() == Some(state) {
                        continue;
                    }
                    tx.execute(
                        "INSERT INTO play_states (
                            file_id, position_ms, duration_ms, watched,
                            last_played_at_epoch_sec, updated_at_epoch_sec
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                         ON CONFLICT(file_id) DO UPDATE SET
                            position_ms = excluded.position_ms,
                            duration_ms = excluded.duration_ms,
                            watched = excluded.watched,
                            last_played_at_epoch_sec = excluded.last_played_at_epoch_sec,
                            updated_at_epoch_sec = excluded.updated_at_epoch_sec",
                        params![
                            entry.file_id as i64,
                            state.position_ms as i64,
                            state.duration_ms as i64,
                            state.watched as i64,
                            state.last_played_at_epoch_sec,
                            state.updated_at_epoch_sec,
                        ],
                    )?;
                    changed_any = true;
                }
                None => {
                    if current.is_some() {
                        tx.execute(
                            "DELETE FROM play_states WHERE file_id = ?1",
                            params![entry.file_id as i64],
                        )?;
                        changed_any = true;
                    }
                }
            }
        }
        if changed_any {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Saves track preferences for a scope.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn save_track_preference(&self, pref: &TrackPreference) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "INSERT INTO track_preferences (
                scope_id, preferred_audio_lang, preferred_audio_track_id,
                preferred_subtitle_lang, preferred_subtitle_track_id,
                preferred_subtitle_lang_2, preferred_subtitle_track_id_2,
                subtitles_enabled
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(scope_id) DO UPDATE SET
                preferred_audio_lang = excluded.preferred_audio_lang,
                preferred_audio_track_id = excluded.preferred_audio_track_id,
                preferred_subtitle_lang = excluded.preferred_subtitle_lang,
                preferred_subtitle_track_id = excluded.preferred_subtitle_track_id,
                preferred_subtitle_lang_2 = excluded.preferred_subtitle_lang_2,
                preferred_subtitle_track_id_2 = excluded.preferred_subtitle_track_id_2,
                subtitles_enabled = excluded.subtitles_enabled",
            params![
                pref.scope_id,
                pref.preferred_audio_lang,
                pref.preferred_audio_track_id,
                pref.preferred_subtitle_lang,
                pref.preferred_subtitle_track_id,
                pref.preferred_subtitle_lang_2,
                pref.preferred_subtitle_track_id_2,
                pref.subtitles_enabled as i64,
            ],
        )?;
        Ok(())
    }

    /// Reads saved track preferences for a scope.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_track_preference(
        &self,
        scope_id: &str,
    ) -> Result<Option<TrackPreference>, StorageError> {
        let conn = self.read_conn()?;
        conn.query_row(
            "SELECT scope_id, preferred_audio_lang, preferred_audio_track_id,
                    preferred_subtitle_lang, preferred_subtitle_track_id,
                    preferred_subtitle_lang_2, preferred_subtitle_track_id_2,
                    subtitles_enabled
             FROM track_preferences WHERE scope_id = ?1",
            params![scope_id],
            |row| {
                Ok(TrackPreference {
                    scope_id: row.get(0)?,
                    preferred_audio_lang: row.get(1)?,
                    preferred_audio_track_id: row.get(2)?,
                    preferred_subtitle_lang: row.get(3)?,
                    preferred_subtitle_track_id: row.get(4)?,
                    preferred_subtitle_lang_2: row.get(5)?,
                    preferred_subtitle_track_id_2: row.get(6)?,
                    subtitles_enabled: row.get::<_, i64>(7)? != 0,
                })
            },
        )
        .optional()
        .map_err(StorageError::from)
    }

    /// Deletes saved track preferences for a scope.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn delete_track_preference(&self, scope_id: &str) -> Result<bool, StorageError> {
        let conn = self.write_conn()?;
        let changed = conn.execute(
            "DELETE FROM track_preferences WHERE scope_id = ?1",
            params![scope_id],
        )?;
        Ok(changed > 0)
    }

    /// Stores a setting value.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "INSERT INTO settings (key, value, updated_at_epoch_sec)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at_epoch_sec = excluded.updated_at_epoch_sec",
            params![key, value, now_epoch_sec()],
        )?;
        Ok(())
    }

    /// Reads a setting value.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StorageError> {
        let conn = self.read_conn()?;
        conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(StorageError::from)
    }

    /// Deletes a setting value.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn delete_setting(&self, key: &str) -> Result<bool, StorageError> {
        let conn = self.write_conn()?;
        let changed = conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(changed > 0)
    }
}
