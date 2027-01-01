use crate::media::load_movie;
use crate::util::{bump_revision, match_status_str, now_epoch_sec};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use velox_model::library::{
    FileTarget, LibraryFile, MatchOrigin, MatchOutcome, MatchStatus, Movie,
};

struct ExistingLink {
    file_id: u64,
    first_seen_at_epoch_sec: i64,
    old_movie_id: Option<u64>,
    old_movie_added_at: Option<i64>,
    old_episode_ids: Vec<u64>,
}

fn load_existing_link(
    conn: &Connection,
    file_id: u64,
) -> Result<Option<ExistingLink>, StorageError> {
    let row: Option<i64> = conn
        .query_row(
            "SELECT first_seen_at_epoch_sec FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    let Some(first_seen_at_epoch_sec) = row else {
        return Ok(None);
    };
    let existing: Option<(u64, i64)> = conn
        .query_row(
            "SELECT movie_id, added_at_epoch_sec FROM movie_files WHERE file_id = ?1",
            params![file_id as i64],
            |row| {
                let movie_id: i64 = row.get(0)?;
                Ok((movie_id as u64, row.get(1)?))
            },
        )
        .optional()?;
    let (old_movie_id, old_movie_added_at) = match existing {
        Some((id, added)) => (Some(id), Some(added)),
        None => (None, None),
    };
    let mut stmt = conn.prepare(
        "SELECT episode_id FROM episode_files WHERE file_id = ?1 ORDER BY episode_id ASC",
    )?;
    let rows = stmt.query_map(params![file_id as i64], |row| row.get::<_, i64>(0))?;
    let mut old_episode_ids = Vec::new();
    for row in rows {
        old_episode_ids.push(row? as u64);
    }
    Ok(Some(ExistingLink {
        file_id,
        first_seen_at_epoch_sec,
        old_movie_id,
        old_movie_added_at,
        old_episode_ids,
    }))
}

fn file_is_manual(conn: &Connection, file_id: u64) -> Result<bool, StorageError> {
    let state: Option<String> = conn
        .query_row(
            "SELECT match_state FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    Ok(state.as_deref() == Some("manual"))
}

/// Moves the choices of a movie or show that is going away to the one that
/// takes its files. A target with choices of its own keeps them.
fn transfer_track_choices(
    conn: &Connection,
    old_scope: &str,
    new_scope: Option<&str>,
) -> Result<(), StorageError> {
    if new_scope == Some(old_scope) {
        return Ok(());
    }
    if let Some(new_scope) = new_scope {
        let taken: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM track_choices WHERE scope_id = ?1)",
            params![new_scope],
            |row| row.get(0),
        )?;
        if !taken {
            conn.execute(
                "UPDATE track_choices SET scope_id = ?1 WHERE scope_id = ?2",
                params![new_scope, old_scope],
            )?;
        }
    }
    // Moving a choice is not the user dropping it: the title it was made for
    // may still be on other devices.
    crate::sync::muted(conn, || {
        conn.execute(
            "DELETE FROM track_choices WHERE scope_id = ?1",
            params![old_scope],
        )?;
        Ok(())
    })?;
    if let Some(new_scope) = new_scope {
        crate::sync::requeue_tracks(conn, new_scope)?;
    }
    Ok(())
}

fn recompute_movie_added(conn: &Connection, movie_id: u64) -> Result<(), StorageError> {
    let min_added: Option<i64> = conn.query_row(
        "SELECT MIN(lf.first_seen_at_epoch_sec)
         FROM movie_files mf
         JOIN library_files lf ON lf.id = mf.file_id
         WHERE mf.movie_id = ?1",
        params![movie_id as i64],
        |row| row.get(0),
    )?;
    if let Some(added) = min_added {
        conn.execute(
            "UPDATE movies SET added_at_epoch_sec = ?1 WHERE id = ?2",
            params![added, movie_id as i64],
        )?;
    }
    Ok(())
}

fn recompute_episode_added(conn: &Connection, episode_id: u64) -> Result<(), StorageError> {
    let min_added: Option<i64> = conn.query_row(
        "SELECT MIN(lf.first_seen_at_epoch_sec)
         FROM episode_files ef
         JOIN library_files lf ON lf.id = ef.file_id
         WHERE ef.episode_id = ?1",
        params![episode_id as i64],
        |row| row.get(0),
    )?;
    conn.execute(
        "UPDATE episodes SET first_file_added_at_epoch_sec = ?1 WHERE id = ?2",
        params![min_added, episode_id as i64],
    )?;
    Ok(())
}

fn recompute_show_added(conn: &Connection, show_id: u64) -> Result<(), StorageError> {
    let (min_added, max_episode): (Option<i64>, Option<i64>) = conn.query_row(
        "SELECT MIN(first_file_added_at_epoch_sec),
                MAX(COALESCE(first_file_added_at_epoch_sec, 0))
         FROM episodes WHERE show_id = ?1",
        params![show_id as i64],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    conn.execute(
        "UPDATE shows
         SET added_at_epoch_sec = ?1,
             latest_episode_added_at_epoch_sec = ?2
         WHERE id = ?3",
        params![
            min_added.unwrap_or(0),
            max_episode.unwrap_or(0),
            show_id as i64
        ],
    )?;
    Ok(())
}

pub(crate) fn recompute_added_for_file(
    conn: &Connection,
    file_id: u64,
) -> Result<(), StorageError> {
    let mut movie_ids = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT movie_id FROM movie_files WHERE file_id = ?1")?;
        let rows = stmt.query_map(params![file_id as i64], |row| row.get::<_, i64>(0))?;
        for row in rows {
            movie_ids.push(row? as u64);
        }
    }
    for movie_id in movie_ids {
        recompute_movie_added(conn, movie_id)?;
    }
    let mut episode_ids = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT episode_id FROM episode_files WHERE file_id = ?1")?;
        let rows = stmt.query_map(params![file_id as i64], |row| row.get::<_, i64>(0))?;
        for row in rows {
            episode_ids.push(row? as u64);
        }
    }
    let mut show_ids = Vec::new();
    for episode_id in episode_ids {
        recompute_episode_added(conn, episode_id)?;
        let show_id: Option<i64> = conn
            .query_row(
                "SELECT show_id FROM episodes WHERE id = ?1",
                params![episode_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(show_id) = show_id {
            let show_id = show_id as u64;
            if !show_ids.contains(&show_id) {
                show_ids.push(show_id);
            }
        }
    }
    for show_id in show_ids {
        recompute_show_added(conn, show_id)?;
    }
    Ok(())
}

fn delete_empty_seasons(conn: &Connection, show_id: u64) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM seasons
         WHERE show_id = ?1
           AND NOT EXISTS (SELECT 1 FROM episodes e WHERE e.season_id = seasons.id)",
        params![show_id as i64],
    )?;
    Ok(())
}

fn show_has_links(conn: &Connection, show_id: u64) -> Result<bool, StorageError> {
    let value: i64 = conn.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM episodes e
            JOIN episode_files ef ON ef.episode_id = e.id
            WHERE e.show_id = ?1
        )",
        params![show_id as i64],
        |row| row.get(0),
    )?;
    Ok(value != 0)
}

pub(crate) fn apply_links_in_tx(
    conn: &Connection,
    file_ids: &[u64],
    target: &FileTarget,
    origin: MatchOrigin,
) -> Result<MatchOutcome<()>, StorageError> {
    let changes: Vec<(u64, FileTarget)> = file_ids
        .iter()
        .map(|file_id| (*file_id, target.clone()))
        .collect();
    apply_links_batch_in_tx(conn, &changes, origin)
}

/// Applies possibly different targets to files in one transaction so old
/// episodes/movies are only cleaned up after every new association is in
/// place. This keeps swapped episode numbers and other cross-file moves from
/// deleting metadata that another file is about to use.
pub(crate) fn apply_links_batch_in_tx(
    conn: &Connection,
    changes: &[(u64, FileTarget)],
    origin: MatchOrigin,
) -> Result<MatchOutcome<()>, StorageError> {
    let mut normalized: Vec<(u64, FileTarget)> = Vec::new();
    for (file_id, target) in changes {
        let target = match target {
            FileTarget::Episodes(ids) if ids.is_empty() => FileTarget::None,
            other => other.clone(),
        };
        normalized.push((*file_id, target));
    }

    for (_, target) in &normalized {
        match target {
            FileTarget::Movie(id) => {
                let exists: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM movies WHERE id = ?1",
                        params![*id as i64],
                        |row| row.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    return Err(StorageError::NotFound {
                        entity: "movie",
                        id: *id,
                    });
                }
            }
            FileTarget::Episodes(ids) => {
                for id in ids {
                    let exists: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM episodes WHERE id = ?1",
                            params![*id as i64],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if exists.is_none() {
                        return Err(StorageError::NotFound {
                            entity: "episode",
                            id: *id,
                        });
                    }
                }
            }
            FileTarget::None => {}
        }
    }

    let mut seen_files = HashSet::new();
    let mut accepted: Vec<(ExistingLink, FileTarget)> = Vec::new();
    let mut linked_ids = Vec::new();
    let mut skipped_ids = Vec::new();
    for (file_id, target) in normalized {
        if !seen_files.insert(file_id) {
            continue;
        }
        if origin == MatchOrigin::Auto && file_is_manual(conn, file_id)? {
            skipped_ids.push(file_id);
            continue;
        }
        match load_existing_link(conn, file_id)? {
            Some(existing) => {
                accepted.push((existing, target));
                linked_ids.push(file_id);
            }
            None => skipped_ids.push(file_id),
        }
    }

    let mut old_movie_ids: Vec<u64> = Vec::new();
    let mut old_episode_ids: Vec<u64> = Vec::new();
    let mut target_movie_ids: Vec<u64> = Vec::new();
    let mut target_episode_ids: Vec<u64> = Vec::new();
    let mut target_show_ids: Vec<u64> = Vec::new();
    for (existing, target) in &accepted {
        if let Some(old_movie) = existing.old_movie_id {
            if !old_movie_ids.contains(&old_movie) {
                old_movie_ids.push(old_movie);
            }
        }
        for old_episode in &existing.old_episode_ids {
            if !old_episode_ids.contains(old_episode) {
                old_episode_ids.push(*old_episode);
            }
        }
        match target {
            FileTarget::Movie(movie_id) => {
                if !target_movie_ids.contains(movie_id) {
                    target_movie_ids.push(*movie_id);
                }
            }
            FileTarget::Episodes(episode_ids) => {
                for episode_id in episode_ids {
                    if !target_episode_ids.contains(episode_id) {
                        target_episode_ids.push(*episode_id);
                    }
                    let show_id: Option<i64> = conn
                        .query_row(
                            "SELECT show_id FROM episodes WHERE id = ?1",
                            params![*episode_id as i64],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if let Some(show_id) = show_id {
                        let show_id = show_id as u64;
                        if !target_show_ids.contains(&show_id) {
                            target_show_ids.push(show_id);
                        }
                    }
                }
            }
            FileTarget::None => {}
        }
    }

    let match_state = match origin {
        MatchOrigin::Manual => "manual",
        MatchOrigin::Auto => "auto",
    };

    for (existing, _) in &accepted {
        conn.execute(
            "DELETE FROM movie_files WHERE file_id = ?1",
            params![existing.file_id as i64],
        )?;
        conn.execute(
            "DELETE FROM episode_files WHERE file_id = ?1",
            params![existing.file_id as i64],
        )?;
    }

    for (existing, target) in &accepted {
        match target {
            FileTarget::Movie(movie_id) => {
                let added_at = if existing.old_movie_id == Some(*movie_id) {
                    existing
                        .old_movie_added_at
                        .unwrap_or(existing.first_seen_at_epoch_sec)
                } else {
                    existing.first_seen_at_epoch_sec
                };
                conn.execute(
                    "INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec)
                     VALUES (?1, ?2, ?3)",
                    params![existing.file_id as i64, *movie_id as i64, added_at],
                )?;
            }
            FileTarget::Episodes(episode_ids) => {
                for episode_id in episode_ids {
                    conn.execute(
                        "INSERT OR IGNORE INTO episode_files (file_id, episode_id)
                         VALUES (?1, ?2)",
                        params![existing.file_id as i64, *episode_id as i64],
                    )?;
                }
            }
            FileTarget::None => {}
        }
        conn.execute(
            "UPDATE files SET match_state = ?1 WHERE id = ?2",
            params![match_state, existing.file_id as i64],
        )?;
    }

    let mut affected_movie_ids = old_movie_ids.clone();
    for movie_id in &target_movie_ids {
        if !affected_movie_ids.contains(movie_id) {
            affected_movie_ids.push(*movie_id);
        }
    }
    let mut affected_episode_ids = old_episode_ids.clone();
    for id in &target_episode_ids {
        if !affected_episode_ids.contains(id) {
            affected_episode_ids.push(*id);
        }
    }
    let mut affected_show_ids: Vec<u64> = Vec::new();
    for episode_id in &affected_episode_ids {
        let show_id: Option<i64> = conn
            .query_row(
                "SELECT show_id FROM episodes WHERE id = ?1",
                params![*episode_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(show_id) = show_id {
            let show_id = show_id as u64;
            if !affected_show_ids.contains(&show_id) {
                affected_show_ids.push(show_id);
            }
        }
    }
    for show_id in &target_show_ids {
        if !affected_show_ids.contains(show_id) {
            affected_show_ids.push(*show_id);
        }
    }

    for movie_id in &affected_movie_ids {
        recompute_movie_added(conn, *movie_id)?;
    }
    for episode_id in &affected_episode_ids {
        recompute_episode_added(conn, *episode_id)?;
    }

    // Cleanup old movies that lost their last file.
    for old_movie in &old_movie_ids {
        if target_movie_ids.contains(old_movie) {
            continue;
        }
        let exists: Option<i64> = conn
            .query_row(
                "SELECT id FROM movies WHERE id = ?1",
                params![*old_movie as i64],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            continue;
        }
        let remaining: i64 = conn.query_row(
            "SELECT COUNT(*) FROM movie_files WHERE movie_id = ?1",
            params![*old_movie as i64],
            |row| row.get(0),
        )?;
        if remaining == 0 {
            let new_scope = if target_movie_ids.len() == 1 {
                Some(format!("movie:{}", target_movie_ids[0]))
            } else {
                None
            };
            transfer_track_choices(conn, &format!("movie:{old_movie}"), new_scope.as_deref())?;
            conn.execute(
                "DELETE FROM movies WHERE id = ?1",
                params![*old_movie as i64],
            )?;
        }
    }

    // Cleanup old episodes that lost their last file only after all files
    // have been associated.
    for old_episode in &old_episode_ids {
        if target_episode_ids.contains(old_episode) {
            continue;
        }
        let exists: Option<i64> = conn
            .query_row(
                "SELECT id FROM episodes WHERE id = ?1",
                params![*old_episode as i64],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            continue;
        }
        let remaining: i64 = conn.query_row(
            "SELECT COUNT(*) FROM episode_files WHERE episode_id = ?1",
            params![*old_episode as i64],
            |row| row.get(0),
        )?;
        if remaining == 0 {
            conn.execute(
                "DELETE FROM episodes WHERE id = ?1",
                params![*old_episode as i64],
            )?;
        }
    }

    let fallback_target_show = if target_show_ids.len() == 1 {
        Some(target_show_ids[0])
    } else {
        None
    };
    for show_id in &affected_show_ids {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT id FROM shows WHERE id = ?1",
                params![*show_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            continue;
        }
        if !target_show_ids.contains(show_id) && !show_has_links(conn, *show_id)? {
            let new_scope = fallback_target_show
                .filter(|target| target != show_id)
                .map(|id| format!("show:{id}"));
            transfer_track_choices(conn, &format!("show:{show_id}"), new_scope.as_deref())?;
            conn.execute("DELETE FROM shows WHERE id = ?1", params![*show_id as i64])?;
        } else {
            delete_empty_seasons(conn, *show_id)?;
            recompute_show_added(conn, *show_id)?;
        }
    }

    Ok(MatchOutcome {
        item: None,
        linked: linked_ids,
        skipped: skipped_ids,
    })
}

fn file_already_has_target(
    conn: &Connection,
    file_id: u64,
    target: &FileTarget,
    origin: MatchOrigin,
) -> Result<bool, StorageError> {
    let expected_state = match origin {
        MatchOrigin::Manual => "manual",
        MatchOrigin::Auto => "auto",
    };
    let state: Option<String> = conn
        .query_row(
            "SELECT match_state FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    if state.as_deref() != Some(expected_state) {
        return Ok(false);
    }
    match target {
        FileTarget::Movie(movie_id) => {
            let movie_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM movie_files WHERE file_id = ?1",
                params![file_id as i64],
                |row| row.get(0),
            )?;
            let matches: i64 = conn.query_row(
                "SELECT COUNT(*) FROM movie_files WHERE file_id = ?1 AND movie_id = ?2",
                params![file_id as i64, *movie_id as i64],
                |row| row.get(0),
            )?;
            let episode_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM episode_files WHERE file_id = ?1",
                params![file_id as i64],
                |row| row.get(0),
            )?;
            Ok(movie_count == 1 && matches == 1 && episode_count == 0)
        }
        FileTarget::Episodes(ids) => {
            let mut wanted: Vec<u64> = ids.clone();
            wanted.sort_unstable();
            wanted.dedup();
            let mut current: Vec<u64> = Vec::new();
            {
                let mut stmt = conn.prepare(
                    "SELECT episode_id FROM episode_files WHERE file_id = ?1 ORDER BY episode_id",
                )?;
                let rows = stmt.query_map(params![file_id as i64], |row| row.get::<_, i64>(0))?;
                for row in rows {
                    current.push(row? as u64);
                }
            }
            let movie_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM movie_files WHERE file_id = ?1",
                params![file_id as i64],
                |row| row.get(0),
            )?;
            Ok(movie_count == 0 && current == wanted)
        }
        FileTarget::None => {
            let movie_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM movie_files WHERE file_id = ?1",
                params![file_id as i64],
                |row| row.get(0),
            )?;
            let episode_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM episode_files WHERE file_id = ?1",
                params![file_id as i64],
                |row| row.get(0),
            )?;
            Ok(movie_count == 0 && episode_count == 0)
        }
    }
}

impl VeloxDatabase {
    /// Links files to a movie, a set of episodes, or no ownership.
    ///
    /// Automatic linking skips files whose match state is manual. Manual
    /// linking records the manual state on the files.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn link_files(
        &self,
        file_ids: &[u64],
        target: &FileTarget,
        origin: MatchOrigin,
    ) -> Result<MatchOutcome<()>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let mut unique: Vec<u64> = Vec::new();
        for file_id in file_ids {
            if !unique.contains(file_id) {
                unique.push(*file_id);
            }
        }
        let mut already_same = !unique.is_empty();
        if already_same {
            for file_id in &unique {
                if !file_already_has_target(&tx, *file_id, target, origin)? {
                    already_same = false;
                    break;
                }
            }
        }
        let outcome = apply_links_in_tx(&tx, file_ids, target, origin)?;
        if !outcome.linked.is_empty() && !already_same {
            crate::util::bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// Splits the selected files out of a movie into a new unmatched movie.
    ///
    /// All selected files must currently belong to the movie and at least one
    /// file must remain on the original movie.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn split_movie(
        &self,
        movie_id: u64,
        file_ids: &[u64],
        title: &str,
        year: Option<u16>,
    ) -> Result<Movie, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let movie = split_movie_in_tx(&tx, movie_id, file_ids, title, year)?;
        crate::util::bump_revision(&tx)?;
        tx.commit()?;
        Ok(movie)
    }

    /// Restores automatic matching for files without changing their links.
    ///
    /// If a linked movie or show no longer has any manual file, its manual
    /// match status is downgraded to auto (with external ids) or unmatched.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn restore_auto_match(&self, file_ids: &[u64]) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        if restore_auto_match_in_tx(&tx, file_ids)? {
            crate::util::bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Lists library files waiting for automatic matching, ordered by id.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_files_to_match(&self, limit: usize) -> Result<Vec<LibraryFile>, StorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {} FROM library_files
             WHERE match_state = 'pending'
             ORDER BY id ASC LIMIT ?1",
            crate::sources::FILE_COLUMNS
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            crate::sources::file_from_row(row, 0)
        })?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Marks pending files as attempted by automatic matching.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn mark_match_attempted(&self, file_ids: &[u64]) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let mut changed = 0_usize;
        for file_id in file_ids {
            changed += tx.execute(
                "UPDATE files SET match_state = 'auto'
                 WHERE id = ?1 AND match_state = 'pending'",
                params![*file_id as i64],
            )?;
        }
        if changed > 0 {
            crate::util::bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn split_movie_in_tx(
    tx: &Connection,
    movie_id: u64,
    file_ids: &[u64],
    title: &str,
    year: Option<u16>,
) -> Result<Movie, StorageError> {
    let movie_exists: Option<i64> = tx
        .query_row(
            "SELECT id FROM movies WHERE id = ?1",
            params![movie_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    if movie_exists.is_none() {
        return Err(StorageError::NotFound {
            entity: "movie",
            id: movie_id,
        });
    }
    let mut unique_files: Vec<u64> = Vec::new();
    for file_id in file_ids {
        if !unique_files.contains(file_id) {
            unique_files.push(*file_id);
        }
    }
    if unique_files.is_empty() {
        return Err(StorageError::InvalidState(
            "split_movie requires at least one file".to_string(),
        ));
    }
    let total_linked: i64 = tx.query_row(
        "SELECT COUNT(*) FROM movie_files WHERE movie_id = ?1",
        params![movie_id as i64],
        |row| row.get(0),
    )?;
    for file_id in &unique_files {
        let belongs: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM movie_files WHERE file_id = ?1 AND movie_id = ?2",
                params![*file_id as i64, movie_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if belongs.is_none() {
            return Err(StorageError::InvalidState(format!(
                "file {file_id} is not linked to movie {movie_id}"
            )));
        }
    }
    if total_linked > 0 && unique_files.len() as i64 >= total_linked {
        return Err(StorageError::InvalidState(
            "split_movie must leave at least one file on the original movie".to_string(),
        ));
    }
    let now = now_epoch_sec();
    let sort_fields = crate::sort::sort_fields(title);
    tx.execute(
            "INSERT INTO movies (
                title, original_title, sort_title, year, overview, runtime_ms,
                rating, tmdb_id, imdb_id, match_status, added_at_epoch_sec,
                title_search, original_search, sort_key, title_pinyin,
                title_initials, original_pinyin, original_initials
             ) VALUES (?1, NULL, ?1, ?2, NULL, NULL, NULL, NULL, NULL, ?3, ?4, ?5, '', ?6, ?7, ?8, '', '')",
            params![
                title,
                year.map(|v| v as i64),
                match_status_str(MatchStatus::Unmatched),
                now,
                crate::util::title_search_text(title),
                sort_fields.sort_key,
                sort_fields.pinyin_full,
                sort_fields.pinyin_initials,
            ],
        )?;
    let new_id = tx.last_insert_rowid() as u64;
    apply_links_in_tx(
        tx,
        &unique_files,
        &FileTarget::Movie(new_id),
        MatchOrigin::Manual,
    )?;
    let movie = load_movie(tx, new_id)?.ok_or(StorageError::NotFound {
        entity: "movie",
        id: new_id,
    })?;
    Ok(movie)
}

/// Returns whether anything changed.
pub(crate) fn restore_auto_match_in_tx(
    tx: &Connection,
    file_ids: &[u64],
) -> Result<bool, StorageError> {
    let mut movie_ids: Vec<u64> = Vec::new();
    let mut show_ids: Vec<u64> = Vec::new();
    let mut changed_any = false;
    for file_id in file_ids {
        let changed = tx.execute(
            "UPDATE files SET match_state = 'pending'
                 WHERE id = ?1 AND match_state != 'pending'",
            params![*file_id as i64],
        )?;
        if changed == 0 {
            continue;
        }
        changed_any = true;
        if let Some(movie_id) = tx
            .query_row(
                "SELECT movie_id FROM movie_files WHERE file_id = ?1",
                params![*file_id as i64],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        {
            let movie_id = movie_id as u64;
            if !movie_ids.contains(&movie_id) {
                movie_ids.push(movie_id);
            }
        }
        let mut stmt = tx.prepare(
            "SELECT DISTINCT e.show_id
                 FROM episode_files ef
                 JOIN episodes e ON e.id = ef.episode_id
                 WHERE ef.file_id = ?1",
        )?;
        let rows = stmt.query_map(params![*file_id as i64], |row| row.get::<_, i64>(0))?;
        for row in rows {
            let show_id = row? as u64;
            if !show_ids.contains(&show_id) {
                show_ids.push(show_id);
            }
        }
    }
    for movie_id in movie_ids {
        let manual_files: i64 = tx.query_row(
            "SELECT COUNT(*)
                 FROM movie_files mf
                 JOIN files f ON f.id = mf.file_id
                 WHERE mf.movie_id = ?1 AND f.match_state = 'manual'",
            params![movie_id as i64],
            |row| row.get(0),
        )?;
        if manual_files == 0 {
            changed_any |= tx.execute(
                "UPDATE movies
                     SET match_status = CASE
                         WHEN tmdb_id IS NOT NULL OR imdb_id IS NOT NULL THEN 'auto'
                         ELSE 'unmatched'
                     END
                     WHERE id = ?1 AND match_status = 'manual'",
                params![movie_id as i64],
            )? > 0;
        }
    }
    for show_id in show_ids {
        let manual_files: i64 = tx.query_row(
            "SELECT COUNT(*)
                 FROM episodes e
                 JOIN episode_files ef ON ef.episode_id = e.id
                 JOIN files f ON f.id = ef.file_id
                 WHERE e.show_id = ?1 AND f.match_state = 'manual'",
            params![show_id as i64],
            |row| row.get(0),
        )?;
        if manual_files == 0 {
            changed_any |= tx.execute(
                "UPDATE shows
                     SET match_status = CASE
                         WHEN tmdb_id IS NOT NULL OR imdb_id IS NOT NULL THEN 'auto'
                         ELSE 'unmatched'
                     END
                     WHERE id = ?1 AND match_status = 'manual'",
                params![show_id as i64],
            )? > 0;
        }
    }
    Ok(changed_any)
}

/// Drops the links that match either condition, ahead of putting copies back.
pub(crate) fn clear_links_for_restore_in_tx(
    conn: &Connection,
    movie_links: &str,
    episode_links: &str,
) -> Result<(), StorageError> {
    conn.execute(&format!("DELETE FROM movie_files WHERE {movie_links}"), [])?;
    conn.execute(
        &format!("DELETE FROM episode_files WHERE {episode_links}"),
        [],
    )?;
    Ok(())
}

/// Puts back one copied row of `movie_files` or `episode_files`.
pub(crate) fn restore_link_row_in_tx(
    conn: &Connection,
    movie: bool,
    columns: &[String],
    row: &[Value],
) -> Result<(), StorageError> {
    let table = if movie {
        "movie_files"
    } else {
        "episode_files"
    };
    let marks = vec!["?"; columns.len()].join(", ");
    conn.execute(
        &format!(
            "INSERT INTO {table} ({}) VALUES ({marks})",
            columns.join(", ")
        ),
        params_from_iter(row),
    )?;
    Ok(())
}

/// Puts back what a file was before a change that is being taken back.
pub(crate) fn restore_file_state_in_tx(
    conn: &Connection,
    file_id: &Value,
    match_state: &Value,
    linked: &Value,
    changed_at: &Value,
) -> Result<(), StorageError> {
    // The state first: its trigger stamps the time, which is then put back.
    conn.execute(
        "UPDATE files SET match_state = ?2, linked = ?3 WHERE id = ?1",
        params![file_id, match_state, linked],
    )?;
    conn.execute(
        "UPDATE files SET match_changed_at_ms = ?2 WHERE id = ?1",
        params![file_id, changed_at],
    )?;
    Ok(())
}

/// Makes the files of unmuted review groups wait for matching again.
pub(crate) fn retry_review_files_in_tx(conn: &Connection) -> Result<(), StorageError> {
    conn.execute(
        "UPDATE files SET match_state = 'pending'
         WHERE match_state = 'auto' AND id IN (
             SELECT f.file_id FROM review_group_files f
             JOIN review_groups g ON g.id = f.group_id WHERE g.muted = 0)",
        [],
    )?;
    Ok(())
}

/// Returns automatic matches in one folder (or its subtree) to pending.
pub(crate) fn reset_auto_match_in_folder(
    conn: &Connection,
    source_id: u64,
    folder: &str,
    include_descendants: bool,
) -> Result<u64, StorageError> {
    let changed = if include_descendants {
        if folder.is_empty() {
            conn.execute(
                "UPDATE files SET match_state = 'pending'
                 WHERE source_id = ?1 AND match_state IN ('auto', 'ignored')",
                params![source_id as i64],
            )?
        } else {
            conn.execute(
                "UPDATE files SET match_state = 'pending'
                 WHERE source_id = ?1 AND match_state IN ('auto', 'ignored')
                   AND (folder = ?2
                        OR substr(folder, 1, length(?2) + 1) = ?2 || '/')",
                params![source_id as i64, folder],
            )?
        }
    } else {
        conn.execute(
            "UPDATE files SET match_state = 'pending'
             WHERE source_id = ?1 AND match_state IN ('auto', 'ignored') AND folder = ?2",
            params![source_id as i64, folder],
        )?
    };
    Ok(changed as u64)
}

/// Returns an automatically matched file to pending after it moved.
pub(crate) fn reset_auto_match_for_moved_file(
    conn: &Connection,
    file_id: u64,
) -> Result<(), StorageError> {
    conn.execute(
        "UPDATE files SET match_state = 'pending'
         WHERE id = ?1 AND match_state IN ('auto', 'ignored')",
        params![file_id as i64],
    )?;
    Ok(())
}

/// Helper used by show matching to resolve a file's season/episode target.
pub(crate) fn ensure_episode_placeholders(
    conn: &Connection,
    show_id: u64,
    season_number: u32,
    episode_numbers: &[u32],
    now: i64,
) -> Result<Vec<u64>, StorageError> {
    if episode_numbers.is_empty() {
        return Ok(Vec::new());
    }
    conn.execute(
        "INSERT OR IGNORE INTO seasons (show_id, season_number) VALUES (?1, ?2)",
        params![show_id as i64, season_number as i64],
    )?;
    let season_id: i64 = conn.query_row(
        "SELECT id FROM seasons WHERE show_id = ?1 AND season_number = ?2",
        params![show_id as i64, season_number as i64],
        |row| row.get(0),
    )?;
    ensure_episode_placeholders_in_season(
        conn,
        show_id,
        season_number,
        season_id,
        episode_numbers,
        now,
    )
}

pub(crate) fn ensure_episode_placeholders_in_season(
    conn: &Connection,
    show_id: u64,
    season_number: u32,
    season_id: i64,
    episode_numbers: &[u32],
    now: i64,
) -> Result<Vec<u64>, StorageError> {
    if episode_numbers.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for number in episode_numbers {
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM episodes
                 WHERE show_id = ?1 AND season_number = ?2 AND episode_number = ?3",
                params![show_id as i64, season_number as i64, *number as i64],
                |row| row.get(0),
            )
            .optional()?;
        let episode_id = match existing {
            Some(id) => id as u64,
            None => {
                conn.execute(
                    "INSERT INTO episodes (
                        show_id, season_id, season_number, episode_number,
                        title, original_title, overview, runtime_ms, rating,
                        tmdb_id, match_status, added_at_epoch_sec,
                        first_file_added_at_epoch_sec
                     ) VALUES (?1, ?2, ?3, ?4, '', NULL, NULL, NULL, NULL,
                               NULL, 'unmatched', ?5, NULL)",
                    params![
                        show_id as i64,
                        season_id,
                        season_number as i64,
                        *number as i64,
                        now,
                    ],
                )?;
                conn.last_insert_rowid() as u64
            }
        };
        if !ids.contains(&episode_id) {
            ids.push(episode_id);
        }
    }
    Ok(ids)
}

/// Resets an automatic or ignored file match to pending after its folder
/// kind changed.
pub(crate) fn reset_auto_match_for_file(
    conn: &Connection,
    file_id: u64,
) -> Result<bool, StorageError> {
    Ok(conn.execute(
        "UPDATE files SET match_state = 'pending'
         WHERE id = ?1 AND match_state IN ('auto', 'ignored')",
        params![file_id as i64],
    )? > 0)
}

/// Updates one movie file's disc/part number inside a transaction.
pub(crate) fn set_movie_part_in_tx(
    conn: &Connection,
    file_id: u64,
    part: Option<u32>,
) -> Result<(), StorageError> {
    conn.execute(
        "UPDATE movie_files SET part = ?1 WHERE file_id = ?2",
        params![part.map(|v| v as i64), file_id as i64],
    )?;
    Ok(())
}

impl VeloxDatabase {
    /// Marks pending files as ignored extras.
    pub fn mark_files_ignored(&self, file_ids: &[u64]) -> Result<u64, StorageError> {
        if file_ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let mut changed = 0_u64;
        for file_id in file_ids {
            changed += tx.execute(
                "UPDATE files SET match_state = 'ignored'
                 WHERE id = ?1 AND match_state = 'pending'",
                params![*file_id as i64],
            )? as u64;
        }
        if changed > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Disconnects automatic links from files and returns them to pending.
    /// Manual links are never changed.
    pub fn disconnect_auto_links(&self, file_ids: &[u64]) -> Result<usize, StorageError> {
        if file_ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let changed = disconnect_auto_links_in_tx(&tx, file_ids)?;
        if changed > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Sets or clears the disc/part number of one movie file.
    pub fn set_movie_file_part(
        &self,
        file_id: u64,
        movie_id: u64,
        part: u32,
    ) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE movie_files SET part = ?1
             WHERE file_id = ?2 AND movie_id = ?3 AND part IS NOT ?1",
            params![part as i64, file_id as i64, movie_id as i64],
        )?;
        if changed > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Links files to episodes of an existing show, creating placeholders.
    pub fn link_show_files_by_id(
        &self,
        show_id: u64,
        entries: &[(u64, u32, Vec<u32>)],
        origin: MatchOrigin,
    ) -> Result<Vec<u64>, StorageError> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = crate::util::now_epoch_sec();
        let mut changes = Vec::new();
        for (file_id, season, episodes) in entries {
            let ids = ensure_episode_placeholders(&tx, show_id, *season, episodes, now)?;
            changes.push((*file_id, FileTarget::Episodes(ids)));
        }
        let outcome = apply_links_batch_in_tx(&tx, &changes, origin)?;
        bump_revision(&tx)?;
        tx.commit()?;
        let mut linked = Vec::new();
        for id in outcome.linked {
            if !linked.contains(&id) {
                linked.push(id);
            }
        }
        Ok(linked)
    }
}

pub(crate) fn disconnect_auto_links_in_tx(
    conn: &rusqlite::Connection,
    file_ids: &[u64],
) -> Result<usize, StorageError> {
    let mut auto_ids = Vec::new();
    for file_id in file_ids {
        let state: Option<String> = conn
            .query_row(
                "SELECT match_state FROM files WHERE id = ?1",
                params![*file_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if matches!(state.as_deref(), Some("auto") | Some("pending")) {
            auto_ids.push(*file_id);
        }
    }
    if auto_ids.is_empty() {
        return Ok(0);
    }
    let changes: Vec<(u64, FileTarget)> = auto_ids
        .iter()
        .map(|file_id| (*file_id, FileTarget::None))
        .collect();
    apply_links_batch_in_tx(conn, &changes, MatchOrigin::Auto)?;
    for file_id in &auto_ids {
        conn.execute(
            "UPDATE files SET match_state = 'pending'
             WHERE id = ?1 AND match_state IN ('auto', 'pending')",
            params![*file_id as i64],
        )?;
    }
    Ok(auto_ids.len())
}

impl VeloxDatabase {
    /// Returns the stored disc/part number for one movie file, if any.
    pub fn get_movie_file_part(&self, file_id: u64) -> Result<Option<u32>, StorageError> {
        let conn = self.read_conn()?;
        let part: Option<Option<i64>> = conn
            .query_row(
                "SELECT part FROM movie_files WHERE file_id = ?1 ORDER BY movie_id ASC LIMIT 1",
                params![file_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        Ok(part.flatten().map(|value| value.max(0) as u32))
    }
}

impl VeloxDatabase {
    /// Moves all files of one movie to another movie, preserving manual state,
    /// and deletes the empty source movie.
    pub fn merge_movie_duplicate(
        &self,
        from_movie_id: u64,
        into_movie_id: u64,
    ) -> Result<(), StorageError> {
        if from_movie_id == into_movie_id {
            return Ok(());
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT id FROM movies WHERE id = ?1",
                params![into_movie_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::NotFound {
                entity: "movie",
                id: into_movie_id,
            });
        }
        let files: Vec<(u64, Option<i64>)> = {
            let mut stmt =
                tx.prepare("SELECT file_id, part FROM movie_files WHERE movie_id = ?1")?;
            let rows = stmt.query_map(params![from_movie_id as i64], |row| {
                Ok((row.get::<_, i64>(0)? as u64, row.get::<_, Option<i64>>(1)?))
            })?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        for (file_id, _part) in files {
            tx.execute(
                "UPDATE movie_files SET movie_id = ?1 WHERE file_id = ?2",
                params![into_movie_id as i64, file_id as i64],
            )?;
        }
        recompute_movie_added(&tx, into_movie_id)?;
        transfer_track_choices(
            &tx,
            &format!("movie:{from_movie_id}"),
            Some(&format!("movie:{into_movie_id}")),
        )?;
        tx.execute(
            "DELETE FROM movies WHERE id = ?1 AND NOT EXISTS (
                SELECT 1 FROM movie_files WHERE movie_id = ?1
             )",
            params![from_movie_id as i64],
        )?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

impl VeloxDatabase {
    /// Merges one duplicate show into another, re-pointing seasons, episodes
    /// and file links, then removes the empty source show.
    pub fn merge_show_duplicate(
        &self,
        from_show_id: u64,
        into_show_id: u64,
    ) -> Result<(), StorageError> {
        if from_show_id == into_show_id {
            return Ok(());
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT id FROM shows WHERE id = ?1",
                params![into_show_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::NotFound {
                entity: "show",
                id: into_show_id,
            });
        }
        let from_seasons: Vec<(u32, Option<String>, Option<String>, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT season_number, title, overview, id FROM seasons WHERE show_id = ?1",
            )?;
            let rows = stmt.query_map(params![from_show_id as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)?.max(0) as u32,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                ))
            })?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        let mut season_map: HashMap<u32, i64> = HashMap::new();
        for (season_number, title, overview, _old_season_id) in &from_seasons {
            tx.execute(
                "INSERT OR IGNORE INTO seasons (show_id, season_number, title, overview)
                 VALUES (?1, ?2, ?3, ?4)",
                params![into_show_id as i64, *season_number as i64, title, overview],
            )?;
            let target_id: i64 = tx.query_row(
                "SELECT id FROM seasons WHERE show_id = ?1 AND season_number = ?2",
                params![into_show_id as i64, *season_number as i64],
                |row| row.get(0),
            )?;
            season_map.insert(*season_number, target_id);
        }
        let from_episodes: Vec<(u64, u32, u32)> = {
            let mut stmt = tx.prepare(
                "SELECT id, season_number, episode_number FROM episodes WHERE show_id = ?1",
            )?;
            let rows = stmt.query_map(params![from_show_id as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)?.max(0) as u64,
                    row.get::<_, i64>(1)?.max(0) as u32,
                    row.get::<_, i64>(2)?.max(0) as u32,
                ))
            })?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        for (old_episode_id, season_number, episode_number) in from_episodes {
            let target_episode: Option<i64> = tx
                .query_row(
                    "SELECT id FROM episodes
                     WHERE show_id = ?1 AND season_number = ?2 AND episode_number = ?3",
                    params![
                        into_show_id as i64,
                        season_number as i64,
                        episode_number as i64
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(target_episode_id) = target_episode {
                let files: Vec<i64> = {
                    let mut stmt =
                        tx.prepare("SELECT file_id FROM episode_files WHERE episode_id = ?1")?;
                    let rows = stmt.query_map(params![old_episode_id as i64], |row| row.get(0))?;
                    let mut list = Vec::new();
                    for row in rows {
                        list.push(row?);
                    }
                    list
                };
                for file_id in files {
                    tx.execute(
                        "INSERT OR IGNORE INTO episode_files (file_id, episode_id) VALUES (?1, ?2)",
                        params![file_id, target_episode_id],
                    )?;
                }
                tx.execute(
                    "DELETE FROM episodes WHERE id = ?1",
                    params![old_episode_id as i64],
                )?;
                recompute_episode_added(&tx, target_episode_id as u64)?;
            } else {
                let target_season = *season_map.get(&season_number).unwrap_or(&0);
                tx.execute(
                    "UPDATE episodes SET show_id = ?1, season_id = ?2 WHERE id = ?3",
                    params![into_show_id as i64, target_season, old_episode_id as i64],
                )?;
                recompute_episode_added(&tx, old_episode_id)?;
            }
        }
        transfer_track_choices(
            &tx,
            &format!("show:{from_show_id}"),
            Some(&format!("show:{into_show_id}")),
        )?;
        recompute_show_added(&tx, into_show_id)?;
        tx.execute(
            "DELETE FROM seasons WHERE show_id = ?1 AND NOT EXISTS (
                SELECT 1 FROM episodes e WHERE e.season_id = seasons.id
             )",
            params![from_show_id as i64],
        )?;
        tx.execute(
            "DELETE FROM shows WHERE id = ?1 AND NOT EXISTS (
                SELECT 1 FROM episodes WHERE show_id = ?1
             )",
            params![from_show_id as i64],
        )?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(())
    }
}
