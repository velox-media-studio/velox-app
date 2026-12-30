use super::*;

#[cfg(test)]
impl VeloxDatabase {
    pub(crate) fn test_write_movie_scrape(
        &self,
        file_ids: &[u64],
        scrape: &MovieScrape,
    ) -> Result<Movie, StorageError> {
        let outcome = self.write_movie_match(file_ids, scrape, MatchOrigin::Auto)?;
        if let Some(item) = outcome.item {
            return Ok(item);
        }
        if file_ids.is_empty() {
            let mut conn = self.write_conn()?;
            let tx = conn.transaction()?;
            let now = now_epoch_sec();
            let movie_id = match find_movie_identity(&tx, scrape, &[], MatchOrigin::Auto)? {
                Some(id) => {
                    update_movie_from_scrape_if_allowed(&tx, id, scrape, MatchOrigin::Auto, now)?;
                    id
                }
                None => insert_movie(&tx, scrape, MatchOrigin::Auto, now)?,
            };
            let movie = load_movie(&tx, movie_id)?.ok_or(StorageError::NotFound {
                entity: "movie",
                id: movie_id,
            })?;
            tx.commit()?;
            return Ok(movie);
        }
        Err(StorageError::InvalidState(
            "test movie match produced no item".into(),
        ))
    }

    pub(crate) fn test_write_show_scrape(&self, scrape: &ShowScrape) -> Result<Show, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let existing = find_show_identity(&tx, scrape, &[], MatchOrigin::Auto)?;
        let show_id = match existing {
            Some(id) => {
                update_show_from_scrape_if_allowed(&tx, id, scrape, MatchOrigin::Auto, now)?;
                id
            }
            None => insert_show(&tx, scrape, MatchOrigin::Auto, now)?,
        };
        let show = load_show(&tx, show_id)?.ok_or(StorageError::NotFound {
            entity: "show",
            id: show_id,
        })?;
        tx.commit()?;
        Ok(show)
    }
}

fn merge_missing_text(old: Option<String>, candidate: Option<String>) -> Option<String> {
    old.filter(|value| !value.trim().is_empty())
        .or_else(|| candidate.filter(|value| !value.trim().is_empty()))
}

impl VeloxDatabase {
    /// Marks a movie as needing metadata completion once TMDB is reachable.
    pub fn set_movie_needs_completion(
        &self,
        movie_id: u64,
        needs_completion: bool,
    ) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let changed = if needs_completion {
            tx.execute(
                "UPDATE movies
                 SET needs_completion = 1, completion_attempts = 0,
                     completion_attempt_at_epoch_sec = NULL
                 WHERE id = ?1 AND needs_completion = 0",
                params![movie_id as i64],
            )?
        } else {
            tx.execute(
                "UPDATE movies SET needs_completion = 0
                 WHERE id = ?1 AND needs_completion != 0",
                params![movie_id as i64],
            )?
        };
        if changed > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Marks a show as needing metadata completion once TMDB is reachable.
    pub fn set_show_needs_completion(
        &self,
        show_id: u64,
        needs_completion: bool,
    ) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let changed = if needs_completion {
            tx.execute(
                "UPDATE shows
                 SET needs_completion = 1, completion_attempts = 0,
                     completion_attempt_at_epoch_sec = NULL
                 WHERE id = ?1 AND needs_completion = 0",
                params![show_id as i64],
            )?
        } else {
            tx.execute(
                "UPDATE shows SET needs_completion = 0
                 WHERE id = ?1 AND needs_completion != 0",
                params![show_id as i64],
            )?
        };
        if changed > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Lists movie ids whose metadata was written without TMDB.
    pub fn list_incomplete_movie_ids(
        &self,
        source_id: Option<u64>,
    ) -> Result<Vec<u64>, StorageError> {
        let conn = self.read_conn()?;
        let mut sql = String::from(
            "SELECT DISTINCT m.id FROM movies m
             JOIN movie_files mf ON mf.movie_id = m.id
             JOIN files f ON f.id = mf.file_id
             JOIN sources s ON s.id = f.source_id
             WHERE m.needs_completion != 0
               AND f.missing_since_epoch_sec IS NULL
               AND s.removed_at_epoch_sec IS NULL",
        );
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(source_id) = source_id {
            sql.push_str(" AND f.source_id = ?");
            values.push(rusqlite::types::Value::Integer(source_id as i64));
        }
        sql.push_str(" ORDER BY m.id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            row.get::<_, i64>(0)
        })?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?.max(0) as u64);
        }
        Ok(ids)
    }

    /// Lists show ids whose metadata was written without TMDB.
    pub fn list_incomplete_show_ids(
        &self,
        source_id: Option<u64>,
    ) -> Result<Vec<u64>, StorageError> {
        let conn = self.read_conn()?;
        let mut sql = String::from(
            "SELECT DISTINCT sh.id FROM shows sh
             JOIN episodes e ON e.show_id = sh.id
             JOIN episode_files ef ON ef.episode_id = e.id
             JOIN files f ON f.id = ef.file_id
             JOIN sources s ON s.id = f.source_id
             WHERE sh.needs_completion != 0
               AND f.missing_since_epoch_sec IS NULL
               AND s.removed_at_epoch_sec IS NULL",
        );
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(source_id) = source_id {
            sql.push_str(" AND f.source_id = ?");
            values.push(rusqlite::types::Value::Integer(source_id as i64));
        }
        sql.push_str(" ORDER BY sh.id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            row.get::<_, i64>(0)
        })?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?.max(0) as u64);
        }
        Ok(ids)
    }

    /// Fills missing movie fields from TMDB metadata without overwriting
    /// existing (for example NFO-derived) content. Credits are replaced when
    /// the scrape has people because TMDB supplies avatars.
    #[allow(clippy::type_complexity)]
    pub fn enrich_movie_from_scrape(
        &self,
        movie_id: u64,
        scrape: &MovieScrape,
    ) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let old: Option<(
            String,
            Option<String>,
            String,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<f64>,
            Option<i64>,
            Option<String>,
            String,
            i64,
        )> = tx
            .query_row(
                "SELECT title, original_title, sort_title, year, overview, runtime_ms,
                        rating, tmdb_id, imdb_id, match_status, needs_completion
                 FROM movies WHERE id = ?1",
                params![movie_id as i64],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get(9)?,
                        row.get(10)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            old_title,
            old_original,
            old_sort,
            old_year,
            old_overview,
            old_runtime,
            old_rating,
            old_tmdb,
            old_imdb,
            old_status,
            old_flag,
        )) = old
        else {
            return Ok(false);
        };
        let placeholder_title = old_title.trim().is_empty() || old_title == "Untitled";
        let title = if placeholder_title && !scrape.title.trim().is_empty() {
            scrape.title.clone()
        } else {
            old_title.clone()
        };
        let original_title =
            merge_missing_text(old_original.clone(), scrape.original_title.clone());
        let sort_title = if placeholder_title {
            non_empty(scrape.sort_title.as_deref())
                .map(str::to_string)
                .unwrap_or_else(|| sort_title_or(None, &title))
        } else {
            old_sort.clone()
        };
        let year = old_year.or_else(|| scrape.year.map(|v| v as i64));
        let overview = merge_missing_text(old_overview.clone(), scrape.overview.clone());
        let runtime_ms = old_runtime.or_else(|| scrape.runtime_ms.map(|v| v as i64));
        let rating = old_rating.or(scrape.rating);
        let tmdb_id = old_tmdb.map(|v| v.max(0) as u64).or(scrape.tmdb_id);
        let imdb_id = merge_missing_text(old_imdb.clone(), scrape.imdb_id.clone());
        let status = if old_status == "manual" {
            MatchStatus::Manual
        } else if tmdb_id.is_some() || non_empty(imdb_id.as_deref()).is_some() {
            MatchStatus::Auto
        } else {
            MatchStatus::Unmatched
        };
        let sort = sort_fields(&sort_title);
        let title_pinyin = sort_fields(&title);
        let original_pinyin = sort_fields(original_title.as_deref().unwrap_or(""));
        let changed_metadata = title != old_title
            || original_title != old_original
            || sort_title != old_sort
            || year != old_year
            || overview != old_overview
            || runtime_ms != old_runtime
            || rating != old_rating
            || tmdb_id != old_tmdb.map(|v| v.max(0) as u64)
            || imdb_id != old_imdb
            || status != match_status_from_str(&old_status).unwrap_or(MatchStatus::Unmatched);
        if changed_metadata {
            tx.execute(
                "UPDATE movies SET
                    title = ?1, original_title = ?2, sort_title = ?3, year = ?4,
                    overview = ?5, runtime_ms = ?6, rating = ?7, tmdb_id = ?8,
                    imdb_id = ?9, match_status = ?10, title_search = ?11,
                    original_search = ?12, sort_key = ?13, title_pinyin = ?14,
                    title_initials = ?15, original_pinyin = ?16, original_initials = ?17,
                    needs_completion = 0
                 WHERE id = ?18",
                params![
                    title,
                    original_title,
                    sort_title,
                    year,
                    overview,
                    runtime_ms,
                    rating,
                    tmdb_id.map(|v| v as i64),
                    imdb_id,
                    match_status_str(status),
                    title_search_text(&title),
                    original_title
                        .as_deref()
                        .map(title_search_text)
                        .unwrap_or_default(),
                    sort.sort_key,
                    title_pinyin.pinyin_full,
                    title_pinyin.pinyin_initials,
                    original_pinyin.pinyin_full,
                    original_pinyin.pinyin_initials,
                    movie_id as i64,
                ],
            )?;
        } else if old_flag != 0 {
            tx.execute(
                "UPDATE movies SET needs_completion = 0 WHERE id = ?1",
                params![movie_id as i64],
            )?;
        }
        let existing_genres: i64 = tx.query_row(
            "SELECT COUNT(*) FROM movie_genres WHERE movie_id = ?1",
            params![movie_id as i64],
            |row| row.get(0),
        )?;
        if existing_genres == 0 && !scrape.genres.is_empty() {
            replace_movie_genres(&tx, movie_id, &scrape.genres)?;
        }
        if !scrape.people.is_empty() {
            replace_credits_on(&tx, "movie", movie_id, &scrape.people)?;
        }
        save_images_on(&tx, MediaRef::Movie(movie_id), &scrape.images, now)?;
        if changed_metadata || old_flag != 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(changed_metadata || old_flag != 0)
    }

    /// Fills missing show fields from TMDB metadata without overwriting
    /// existing (for example NFO-derived) content.
    #[allow(clippy::type_complexity)]
    pub fn enrich_show_from_scrape(
        &self,
        show_id: u64,
        scrape: &ShowScrape,
    ) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let old: Option<(
            String,
            Option<String>,
            String,
            Option<i64>,
            Option<String>,
            Option<f64>,
            Option<i64>,
            Option<String>,
            String,
            i64,
        )> = tx
            .query_row(
                "SELECT title, original_title, sort_title, year, overview, rating,
                        tmdb_id, imdb_id, match_status, needs_completion
                 FROM shows WHERE id = ?1",
                params![show_id as i64],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get(9)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            old_title,
            old_original,
            old_sort,
            old_year,
            old_overview,
            old_rating,
            old_tmdb,
            old_imdb,
            old_status,
            _old_flag,
        )) = old
        else {
            return Ok(false);
        };
        let placeholder_title = old_title.trim().is_empty() || old_title == "Untitled";
        let title = if placeholder_title && !scrape.title.trim().is_empty() {
            scrape.title.clone()
        } else {
            old_title.clone()
        };
        let original_title =
            merge_missing_text(old_original.clone(), scrape.original_title.clone());
        let sort_title = if placeholder_title {
            non_empty(scrape.sort_title.as_deref())
                .map(str::to_string)
                .unwrap_or_else(|| sort_title_or(None, &title))
        } else {
            old_sort.clone()
        };
        let year = old_year.or_else(|| scrape.year.map(|v| v as i64));
        let overview = merge_missing_text(old_overview.clone(), scrape.overview.clone());
        let rating = old_rating.or(scrape.rating);
        let tmdb_id = old_tmdb.map(|v| v.max(0) as u64).or(scrape.tmdb_id);
        let imdb_id = merge_missing_text(old_imdb.clone(), scrape.imdb_id.clone());
        let status = if old_status == "manual" {
            MatchStatus::Manual
        } else if tmdb_id.is_some() || non_empty(imdb_id.as_deref()).is_some() {
            MatchStatus::Auto
        } else {
            MatchStatus::Unmatched
        };
        let sort = sort_fields(&sort_title);
        let title_pinyin = sort_fields(&title);
        let original_pinyin = sort_fields(original_title.as_deref().unwrap_or(""));
        let changed_metadata = title != old_title
            || original_title != old_original
            || sort_title != old_sort
            || year != old_year
            || overview != old_overview
            || rating != old_rating
            || tmdb_id != old_tmdb.map(|v| v.max(0) as u64)
            || imdb_id != old_imdb
            || status != match_status_from_str(&old_status).unwrap_or(MatchStatus::Unmatched);
        if changed_metadata {
            tx.execute(
                "UPDATE shows SET
                    title = ?1, original_title = ?2, sort_title = ?3, year = ?4,
                    overview = ?5, rating = ?6, tmdb_id = ?7, imdb_id = ?8,
                    match_status = ?9, title_search = ?10, original_search = ?11,
                    sort_key = ?12, title_pinyin = ?13, title_initials = ?14,
                    original_pinyin = ?15, original_initials = ?16
                 WHERE id = ?17",
                params![
                    title,
                    original_title,
                    sort_title,
                    year,
                    overview,
                    rating,
                    tmdb_id.map(|v| v as i64),
                    imdb_id,
                    match_status_str(status),
                    title_search_text(&title),
                    original_title
                        .as_deref()
                        .map(title_search_text)
                        .unwrap_or_default(),
                    sort.sort_key,
                    title_pinyin.pinyin_full,
                    title_pinyin.pinyin_initials,
                    original_pinyin.pinyin_full,
                    original_pinyin.pinyin_initials,
                    show_id as i64,
                ],
            )?;
        }
        let existing_genres: i64 = tx.query_row(
            "SELECT COUNT(*) FROM show_genres WHERE show_id = ?1",
            params![show_id as i64],
            |row| row.get(0),
        )?;
        if existing_genres == 0 && !scrape.genres.is_empty() {
            replace_show_genres(&tx, show_id, &scrape.genres)?;
        }
        if !scrape.people.is_empty() {
            replace_credits_on(&tx, "show", show_id, &scrape.people)?;
        }
        save_images_on(&tx, MediaRef::Show(show_id), &scrape.images, now)?;
        if changed_metadata {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(changed_metadata)
    }

    /// Updates last scan time without changing the library revision.
    pub fn touch_source_scan_time(&self, source_id: u64) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "UPDATE sources SET last_scan_at_epoch_sec = ?1 WHERE id = ?2",
            params![now_epoch_sec(), source_id as i64],
        )?;
        Ok(())
    }
}

impl VeloxDatabase {
    /// Lists season numbers that have at least one present library file.
    pub fn list_show_linked_seasons(&self, show_id: u64) -> Result<Vec<u32>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT e.season_number
             FROM episodes e
             JOIN episode_files ef ON ef.episode_id = e.id
             JOIN present_files f ON f.id = ef.file_id
             WHERE e.show_id = ?1
             ORDER BY e.season_number ASC",
        )?;
        let rows = stmt.query_map(params![show_id as i64], |row| row.get::<_, i64>(0))?;
        let mut seasons = Vec::new();
        for row in rows {
            seasons.push(row?.max(0) as u32);
        }
        Ok(seasons)
    }

    /// Fills missing season fields from TMDB without overwriting existing
    /// (for example NFO-derived) content.
    pub fn enrich_season_from_scrape(
        &self,
        show_id: u64,
        scrape: &SeasonScrape,
    ) -> Result<Season, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let changed = enrich_season_in_tx(&tx, show_id, scrape, now)?;
        let sql = format!(
            "SELECT {SEASON_COLUMNS} FROM seasons WHERE show_id = ?1 AND season_number = ?2"
        );
        let season = tx.query_row(
            &sql,
            params![show_id as i64, scrape.season_number as i64],
            |row| season_from_row(row, 0),
        )?;
        if changed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(season)
    }

    /// Fills missing season and episode fields in one transaction.
    pub fn enrich_season_bundle_from_scrapes(
        &self,
        show_id: u64,
        season: &SeasonScrape,
        episodes: &[EpisodeScrape],
    ) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let mut changed = enrich_season_in_tx(&tx, show_id, season, now)?;
        for episode in episodes {
            changed |= enrich_episode_in_tx(&tx, show_id, season.season_number, episode, now)?;
        }
        if changed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Fills missing episode fields from TMDB without overwriting existing
    /// (for example NFO-derived) content.
    pub fn enrich_episode_from_scrape(
        &self,
        show_id: u64,
        season_number: u32,
        scrape: &EpisodeScrape,
    ) -> Result<Episode, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let changed = enrich_episode_in_tx(&tx, show_id, season_number, scrape, now)?;
        let episode_id: u64 = tx.query_row(
            "SELECT id FROM episodes
             WHERE show_id = ?1 AND season_number = ?2 AND episode_number = ?3",
            params![
                show_id as i64,
                season_number as i64,
                scrape.episode_number as i64
            ],
            |row| row.get::<_, i64>(0),
        )? as u64;
        let episode = load_episode(&tx, episode_id)?.ok_or(StorageError::NotFound {
            entity: "episode",
            id: episode_id,
        })?;
        if changed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(episode)
    }

    /// Clears the show completion flag after all episodes have metadata.
    pub fn clear_show_completion(&self, show_id: u64) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE shows
             SET needs_completion = 0, completion_attempts = 0,
                 completion_attempt_at_epoch_sec = NULL
             WHERE id = ?1
               AND (needs_completion != 0 OR completion_attempts != 0
                    OR completion_attempt_at_epoch_sec IS NOT NULL)",
            params![show_id as i64],
        )?;
        if changed > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// True when a linked episode still has no title or overview.
    pub fn show_has_incomplete_episodes(&self, show_id: u64) -> Result<bool, StorageError> {
        let conn = self.read_conn()?;
        let found: i64 = conn.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM episodes e
                JOIN episode_files ef ON ef.episode_id = e.id
                JOIN files f ON f.id = ef.file_id
                WHERE e.show_id = ?1
                  AND f.missing_since_epoch_sec IS NULL
                  AND (trim(e.title) = '' OR e.overview IS NULL
                       OR trim(e.overview) = '')
             )",
            params![show_id as i64],
            |row| row.get(0),
        )?;
        Ok(found != 0)
    }
}

fn enrich_season_in_tx(
    conn: &Connection,
    show_id: u64,
    scrape: &SeasonScrape,
    now: i64,
) -> Result<bool, StorageError> {
    conn.execute(
        "INSERT OR IGNORE INTO seasons (show_id, season_number) VALUES (?1, ?2)",
        params![show_id as i64, scrape.season_number as i64],
    )?;
    let (season_id, old_title, old_overview): (i64, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT id, title, overview FROM seasons
         WHERE show_id = ?1 AND season_number = ?2",
            params![show_id as i64, scrape.season_number as i64],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
    let new_title = merge_missing_text(old_title.clone(), scrape.title.clone());
    let new_overview = merge_missing_text(old_overview.clone(), scrape.overview.clone());
    let mut changed = false;
    if new_title != old_title || new_overview != old_overview {
        conn.execute(
            "UPDATE seasons SET title = ?1, overview = ?2 WHERE id = ?3",
            params![new_title, new_overview, season_id],
        )?;
        changed = true;
    }
    if !scrape.images.is_empty() {
        save_images_on(
            conn,
            MediaRef::Season(season_id as u64),
            &scrape.images,
            now,
        )?;
        changed = true;
    }
    Ok(changed)
}

#[allow(clippy::type_complexity)]
fn enrich_episode_in_tx(
    conn: &Connection,
    show_id: u64,
    season_number: u32,
    scrape: &EpisodeScrape,
    now: i64,
) -> Result<bool, StorageError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM episodes
             WHERE show_id = ?1 AND season_number = ?2 AND episode_number = ?3",
            params![
                show_id as i64,
                season_number as i64,
                scrape.episode_number as i64
            ],
            |row| row.get(0),
        )
        .optional()?;
    let Some(episode_id) = exists else {
        let (_, changed) = write_episode_scrape_in_tx(conn, show_id, season_number, scrape, now)?;
        return Ok(changed);
    };
    let old: (
        String,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<f64>,
        Option<i64>,
        String,
    ) = conn.query_row(
        "SELECT title, original_title, overview, runtime_ms, rating, tmdb_id, match_status
         FROM episodes WHERE id = ?1",
        params![episode_id],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        },
    )?;
    let title = if old.0.trim().is_empty() {
        scrape.title.clone()
    } else {
        old.0.clone()
    };
    let original_title = merge_missing_text(old.1.clone(), scrape.original_title.clone());
    let overview = merge_missing_text(old.2.clone(), scrape.overview.clone());
    let runtime_ms = old.3.or_else(|| scrape.runtime_ms.map(|v| v as i64));
    let rating = old.4.or(scrape.rating);
    let tmdb_id = old.5.or_else(|| scrape.tmdb_id.map(|v| v as i64));
    let status = if tmdb_id.is_some() {
        MatchStatus::Auto
    } else {
        MatchStatus::Unmatched
    };
    let changed_meta = title != old.0
        || original_title != old.1
        || overview != old.2
        || runtime_ms != old.3
        || rating != old.4
        || tmdb_id != old.5
        || match_status_str(status) != old.6;
    if changed_meta {
        conn.execute(
            "UPDATE episodes SET
                title = ?1, original_title = ?2, overview = ?3,
                runtime_ms = ?4, rating = ?5, tmdb_id = ?6, match_status = ?7
             WHERE id = ?8",
            params![
                title,
                original_title,
                overview,
                runtime_ms,
                rating,
                tmdb_id,
                match_status_str(status),
                episode_id,
            ],
        )?;
    }
    let mut changed = changed_meta;
    if !scrape.people.is_empty() {
        replace_credits_on(conn, "episode", episode_id as u64, &scrape.people)?;
        changed = true;
    }
    if !scrape.images.is_empty() {
        save_images_on(
            conn,
            MediaRef::Episode(episode_id as u64),
            &scrape.images,
            now,
        )?;
        changed = true;
    }
    Ok(changed)
}
