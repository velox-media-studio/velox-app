use crate::util::bump_revision;
use crate::{review, StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use velox_model::library::{
    EpisodeScrape, FileTarget, MatchOrigin, MovieScrape, NewReviewGroup, SeasonScrape, ShowFile,
    ShowScrape,
};

/// How a show built from file and folder names finds the one it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShowByName {
    /// The year of a later season, as in `Title S02 2021`: a show of that
    /// year is still looked for, but the year is not written as the show's.
    pub season_year: Option<u16>,
}

/// One link/write action resolved by the library pipeline.
#[derive(Debug, Clone)]
pub enum GroupLinkWrite {
    FollowMovie {
        file_ids: Vec<u64>,
        movie_id: u64,
        parts: Vec<(u64, Option<u32>)>,
    },
    FollowShow {
        show_id: u64,
        entries: Vec<(u64, u32, Vec<u32>)>,
        season_writes: Vec<(SeasonScrape, Vec<EpisodeScrape>)>,
        episode_scrapes: Vec<(u32, EpisodeScrape)>,
        needs_completion: bool,
    },
    LinkMovie {
        files: Vec<(u64, Option<u32>)>,
        scrape: MovieScrape,
        needs_completion: bool,
    },
    LinkShow {
        files: Vec<ShowFile>,
        scrape: ShowScrape,
        needs_completion: bool,
        season_writes: Vec<(SeasonScrape, Vec<EpisodeScrape>)>,
        episode_scrapes: Vec<(u32, EpisodeScrape)>,
        /// Set for a show known only by its names.
        by_name: Option<ShowByName>,
    },
}

/// All database changes for one match group, applied in one transaction.
pub struct GroupApply<'a> {
    pub source_id: u64,
    pub touched_file_ids: &'a [u64],
    pub disconnect_auto_files: &'a [u64],
    /// Files that shared a movie with files now written as another film.
    pub separated_files: &'a [u64],
    pub write: Option<&'a GroupLinkWrite>,
    pub review: Option<&'a NewReviewGroup>,
    pub now: i64,
}

#[derive(Debug, Default)]
pub struct GroupApplySummary {
    pub movie_ids: Vec<u64>,
    pub show_ids: Vec<u64>,
    pub episode_files_linked: u64,
    pub reviews_saved: u64,
}

fn load_mute_map(
    conn: &Connection,
    source_id: u64,
    file_ids: &[u64],
) -> Result<HashMap<u64, bool>, StorageError> {
    let mut map = HashMap::new();
    if file_ids.is_empty() {
        return Ok(map);
    }
    for chunk in file_ids.chunks(500) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let sql = format!(
            "SELECT rgf.file_id, rg.muted
             FROM review_group_files rgf
             JOIN review_groups rg ON rg.id = rgf.group_id
             WHERE rg.source_id = ?1 AND rgf.file_id IN ({placeholders})"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(source_id as i64)];
        for id in chunk {
            values.push(rusqlite::types::Value::Integer(*id as i64));
        }
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? != 0))
        })?;
        for row in rows {
            let (file_id, muted) = row?;
            map.insert(file_id, muted);
        }
    }
    Ok(map)
}

fn set_movie_completion_in_tx(
    conn: &Connection,
    movie_id: u64,
    needs: bool,
) -> Result<bool, StorageError> {
    let changed = if needs {
        conn.execute(
            "UPDATE movies
             SET needs_completion = 1, completion_attempts = 0,
                 completion_attempt_at_epoch_sec = NULL
             WHERE id = ?1 AND needs_completion = 0",
            params![movie_id as i64],
        )?
    } else {
        conn.execute(
            "UPDATE movies SET needs_completion = 0
             WHERE id = ?1 AND needs_completion != 0",
            params![movie_id as i64],
        )?
    };
    Ok(changed > 0)
}

fn set_show_completion_in_tx(
    conn: &Connection,
    show_id: u64,
    needs: bool,
) -> Result<bool, StorageError> {
    let changed = if needs {
        conn.execute(
            "UPDATE shows
             SET needs_completion = 1, completion_attempts = 0,
                 completion_attempt_at_epoch_sec = NULL
             WHERE id = ?1 AND needs_completion = 0",
            params![show_id as i64],
        )?
    } else {
        conn.execute(
            "UPDATE shows SET needs_completion = 0
             WHERE id = ?1 AND needs_completion != 0",
            params![show_id as i64],
        )?
    };
    Ok(changed > 0)
}

fn exists(conn: &Connection, table: &str, id: u64) -> Result<bool, StorageError> {
    Ok(conn.query_row(
        &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ?1)"),
        [id as i64],
        |row| row.get(0),
    )?)
}

impl VeloxDatabase {
    /// Applies all writes for one match group in a single transaction and
    /// bumps the library revision at most once, and only when something
    /// actually changed.
    pub fn apply_group(&self, input: &GroupApply<'_>) -> Result<GroupApplySummary, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let mut touched: Vec<u64> = input.touched_file_ids.to_vec();
        if let Some(review) = input.review {
            for id in &review.file_ids {
                if !touched.contains(id) {
                    touched.push(*id);
                }
            }
        }
        let has_old_review = if input.review.is_none() && !touched.is_empty() {
            let mut found = false;
            for chunk in touched.chunks(500) {
                let placeholders = vec!["?"; chunk.len()].join(", ");
                let sql = format!(
                    "SELECT 1 FROM review_group_files
                     WHERE file_id IN ({placeholders}) LIMIT 1"
                );
                let mut values: Vec<rusqlite::types::Value> = Vec::new();
                for id in chunk {
                    values.push(rusqlite::types::Value::Integer(*id as i64));
                }
                let mut stmt = tx.prepare(&sql)?;
                if stmt
                    .query_row(rusqlite::params_from_iter(values), |row| {
                        row.get::<_, i64>(0)
                    })
                    .optional()?
                    .is_some()
                {
                    found = true;
                    break;
                }
            }
            found
        } else {
            true
        };
        let needs_review = input.review.is_some() || has_old_review;
        let old_mute = if needs_review {
            load_mute_map(&tx, input.source_id, &touched)?
        } else {
            HashMap::new()
        };
        let before = if needs_review {
            review::review_fingerprint_for_files(&tx, input.source_id, &touched)?
        } else {
            String::new()
        };
        let mut summary = GroupApplySummary::default();
        let mut changed = false;

        let disconnected =
            crate::links::disconnect_auto_links_in_tx(&tx, input.disconnect_auto_files)?;
        if disconnected > 0 {
            changed = true;
        }

        if let Some(write) = input.write {
            match write {
                GroupLinkWrite::FollowMovie {
                    file_ids,
                    movie_id,
                    parts,
                } if exists(&tx, "movies", *movie_id)? => {
                    let outcome = crate::links::apply_links_in_tx(
                        &tx,
                        file_ids,
                        &FileTarget::Movie(*movie_id),
                        MatchOrigin::Auto,
                    )?;
                    if !outcome.linked.is_empty() {
                        changed = true;
                        if !summary.movie_ids.contains(movie_id) {
                            summary.movie_ids.push(*movie_id);
                        }
                        let part_map: HashMap<u64, Option<u32>> = parts.iter().copied().collect();
                        for file_id in &outcome.linked {
                            if let Some(part) = part_map.get(file_id).copied().flatten() {
                                crate::links::set_movie_part_in_tx(&tx, *file_id, Some(part))?;
                            }
                        }
                    }
                }
                GroupLinkWrite::FollowShow {
                    show_id,
                    entries,
                    season_writes,
                    episode_scrapes,
                    needs_completion,
                } if exists(&tx, "shows", *show_id)? => {
                    let now = input.now;
                    let mut changes = Vec::new();
                    for (file_id, season, episodes) in entries {
                        let mut ids = crate::media::same_file_episodes(&tx, *file_id, *show_id)?;
                        if ids.is_empty() {
                            ids = crate::links::ensure_episode_placeholders(
                                &tx, *show_id, *season, episodes, now,
                            )?;
                        }
                        changes.push((*file_id, FileTarget::Episodes(ids)));
                    }
                    let outcome =
                        crate::links::apply_links_batch_in_tx(&tx, &changes, MatchOrigin::Auto)?;
                    if !outcome.linked.is_empty() {
                        changed = true;
                        if !summary.show_ids.contains(show_id) {
                            summary.show_ids.push(*show_id);
                        }
                        summary.episode_files_linked += outcome.linked.len() as u64;
                        if *needs_completion {
                            changed |= set_show_completion_in_tx(&tx, *show_id, true)?;
                        }
                        for (season, episodes) in season_writes {
                            changed |= crate::media::write_season_scrape_in_tx(
                                &tx, *show_id, season, now,
                            )?;
                            for episode in episodes {
                                let (_, episode_changed) =
                                    crate::media::write_episode_scrape_in_tx(
                                        &tx,
                                        *show_id,
                                        season.season_number,
                                        episode,
                                        now,
                                    )?;
                                changed |= episode_changed;
                            }
                        }
                        for (season_number, episode) in episode_scrapes {
                            let (_, episode_changed) = crate::media::write_episode_scrape_in_tx(
                                &tx,
                                *show_id,
                                *season_number,
                                episode,
                                now,
                            )?;
                            changed |= episode_changed;
                        }
                    }
                }
                // The user moved the title away while it was being matched.
                GroupLinkWrite::FollowMovie { .. } | GroupLinkWrite::FollowShow { .. } => {}
                GroupLinkWrite::LinkMovie {
                    files,
                    scrape,
                    needs_completion,
                } => {
                    changed |=
                        crate::media::leave_other_movie(&tx, input.separated_files, scrape)? > 0;
                    let (outcome, wrote) = crate::media::write_movie_match_in_tx(
                        &tx,
                        files,
                        scrape,
                        MatchOrigin::Auto,
                        input.now,
                    )?;
                    changed |= wrote;
                    if let Some(movie) = &outcome.item {
                        if *needs_completion {
                            changed |= set_movie_completion_in_tx(&tx, movie.id, true)?;
                        }
                        if !outcome.linked.is_empty() && !summary.movie_ids.contains(&movie.id) {
                            summary.movie_ids.push(movie.id);
                        }
                        changed |= !outcome.linked.is_empty();
                    }
                }
                GroupLinkWrite::LinkShow {
                    files,
                    scrape,
                    needs_completion,
                    season_writes,
                    episode_scrapes,
                    by_name,
                } => {
                    let now = input.now;
                    let (outcome, wrote) = crate::media::write_show_match_in_tx(
                        &tx,
                        files,
                        scrape,
                        MatchOrigin::Auto,
                        *by_name,
                        now,
                    )?;
                    changed |= wrote;
                    if let Some(show) = &outcome.item {
                        if *needs_completion {
                            changed |= set_show_completion_in_tx(&tx, show.id, true)?;
                        }
                        if !outcome.linked.is_empty() {
                            changed = true;
                            if !summary.show_ids.contains(&show.id) {
                                summary.show_ids.push(show.id);
                            }
                            summary.episode_files_linked += outcome.linked.len() as u64;
                            for (season, episodes) in season_writes {
                                changed |= crate::media::write_season_scrape_in_tx(
                                    &tx, show.id, season, now,
                                )?;
                                for episode in episodes {
                                    let (_, episode_changed) =
                                        crate::media::write_episode_scrape_in_tx(
                                            &tx,
                                            show.id,
                                            season.season_number,
                                            episode,
                                            now,
                                        )?;
                                    changed |= episode_changed;
                                }
                            }
                            for (season_number, episode) in episode_scrapes {
                                let (_, episode_changed) =
                                    crate::media::write_episode_scrape_in_tx(
                                        &tx,
                                        show.id,
                                        *season_number,
                                        episode,
                                        now,
                                    )?;
                                changed |= episode_changed;
                            }
                        }
                    }
                }
            }
        }

        if let Some(review) = input.review {
            let result = review::replace_review_groups_in_tx(
                &tx,
                input.source_id,
                Some(&touched),
                std::slice::from_ref(review),
                Some(old_mute.clone()),
                false,
            )?;
            summary.reviews_saved = result.groups_saved;
        } else if needs_review && !touched.is_empty() {
            let _ = review::replace_review_groups_in_tx(
                &tx,
                input.source_id,
                Some(&touched),
                &[],
                Some(old_mute.clone()),
                false,
            )?;
        }
        if needs_review {
            let after = review::review_fingerprint_for_files(&tx, input.source_id, &touched)?;
            if before != after {
                changed = true;
            }
        }
        if changed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(summary)
    }

    /// Returns whether an entity with the given TMDB id already exists.
    pub fn find_movie_id_by_tmdb(&self, tmdb_id: u64) -> Result<Option<u64>, StorageError> {
        let conn = self.read_conn()?;
        conn.query_row(
            "SELECT id FROM movies WHERE tmdb_id = ?1 ORDER BY id ASC LIMIT 1",
            params![tmdb_id as i64],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map(|value| value.map(|id| id.max(0) as u64))
        .map_err(StorageError::from)
    }

    /// Returns whether a show with the given TMDB id already exists.
    pub fn find_show_id_by_tmdb(&self, tmdb_id: u64) -> Result<Option<u64>, StorageError> {
        let conn = self.read_conn()?;
        conn.query_row(
            "SELECT id FROM shows WHERE tmdb_id = ?1 ORDER BY id ASC LIMIT 1",
            params![tmdb_id as i64],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map(|value| value.map(|id| id.max(0) as u64))
        .map_err(StorageError::from)
    }
}
