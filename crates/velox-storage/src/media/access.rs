use super::*;

impl VeloxDatabase {
    /// Reads a movie by id.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_movie(&self, movie_id: u64) -> Result<Option<Movie>, StorageError> {
        let conn = self.read_conn()?;
        load_movie(&conn, movie_id)
    }

    /// Reads a show by id.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_show(&self, show_id: u64) -> Result<Option<Show>, StorageError> {
        let conn = self.read_conn()?;
        load_show(&conn, show_id)
    }

    /// Reads an episode by id.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_episode(&self, episode_id: u64) -> Result<Option<Episode>, StorageError> {
        let conn = self.read_conn()?;
        load_episode(&conn, episode_id)
    }

    /// Adds or updates a person, matching by TMDB id, then IMDb id, then name.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn upsert_person(&self, input: &PersonInput) -> Result<Person, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let (id, changed) =
            upsert_person_on(&tx, &input.name, input.tmdb_id, input.imdb_id.as_deref())?;
        let tmdb: Option<i64> = tx.query_row(
            "SELECT tmdb_id FROM people WHERE id = ?1",
            params![id as i64],
            |row| row.get(0),
        )?;
        let imdb: Option<String> = tx.query_row(
            "SELECT imdb_id FROM people WHERE id = ?1",
            params![id as i64],
            |row| row.get(0),
        )?;
        let name: String = tx.query_row(
            "SELECT name FROM people WHERE id = ?1",
            params![id as i64],
            |row| row.get(0),
        )?;
        if changed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(Person {
            id,
            name,
            tmdb_id: tmdb.map(|v| v.max(0) as u64),
            imdb_id: imdb,
            avatar: None,
        })
    }

    /// Writes a scraped movie match and links the given files to it.
    ///
    /// Existing movies are found by TMDB id, IMDb id, current non-manual
    /// movie, then normalized title and year. Manual matches only use ids or
    /// a manual title/year item without ids. Missing fields in a new scrape
    /// never erase existing metadata.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_movie_match(
        &self,
        file_ids: &[u64],
        scrape: &MovieScrape,
        origin: MatchOrigin,
    ) -> Result<MatchOutcome<Movie>, StorageError> {
        let files: Vec<(u64, Option<u32>)> = file_ids.iter().map(|id| (*id, None)).collect();
        self.write_movie_match_with_parts(&files, scrape, origin)
    }

    /// Writes a scraped movie match and links files with optional disc/part
    /// numbers. Files sharing a movie and part number are segments of one
    /// version. Missing fields in a new scrape never erase existing metadata.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_movie_match_with_parts(
        &self,
        files: &[(u64, Option<u32>)],
        scrape: &MovieScrape,
        origin: MatchOrigin,
    ) -> Result<MatchOutcome<Movie>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let mut unique_files = Vec::new();
        let mut part_by_file: std::collections::HashMap<u64, Option<u32>> =
            std::collections::HashMap::new();
        for (file_id, part) in files {
            push_unique(&mut unique_files, *file_id);
            part_by_file.insert(*file_id, *part);
        }
        if unique_files.is_empty() {
            let item =
                match find_movie_by_external_ids(&tx, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
                    Some(id) => {
                        update_movie_from_scrape_if_allowed(&tx, id, scrape, origin, now)?;
                        load_movie(&tx, id)?
                    }
                    None => None,
                };
            if item.is_some() {
                bump_revision(&tx)?;
            }
            tx.commit()?;
            return Ok(MatchOutcome {
                item,
                linked: Vec::new(),
                skipped: Vec::new(),
            });
        }
        let mut eligible = Vec::new();
        let mut skipped = Vec::new();
        for file_id in &unique_files {
            if file_eligible_for_origin(&tx, *file_id, origin)? {
                eligible.push(*file_id);
            } else {
                skipped.push(*file_id);
            }
        }
        if eligible.is_empty() {
            let item =
                match find_movie_by_external_ids(&tx, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
                    Some(id) => {
                        update_movie_from_scrape_if_allowed(&tx, id, scrape, origin, now)?;
                        load_movie(&tx, id)?
                    }
                    None => None,
                };
            if item.is_some() {
                bump_revision(&tx)?;
            }
            tx.commit()?;
            return Ok(MatchOutcome {
                item,
                linked: Vec::new(),
                skipped,
            });
        }
        let existing = find_movie_identity(&tx, scrape, &eligible, origin)?;
        let movie_id = match existing {
            Some(id) => {
                update_movie_from_scrape_if_allowed(&tx, id, scrape, origin, now)?;
                id
            }
            None => insert_movie(&tx, scrape, origin, now)?,
        };
        let outcome = apply_links_in_tx(&tx, &unique_files, &FileTarget::Movie(movie_id), origin)?;
        for file_id in &outcome.linked {
            let part = part_by_file.get(file_id).copied().flatten();
            crate::links::set_movie_part_in_tx(&tx, *file_id, part)?;
        }
        let item = load_movie(&tx, movie_id)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(MatchOutcome {
            item,
            linked: outcome.linked,
            skipped: outcome.skipped,
        })
    }

    /// Writes a scraped show match and links each file to the requested
    /// season/episode placeholders.
    ///
    /// A ShowFile with no episode numbers detaches the file from the show.
    /// Existing episode metadata is never copied between shows; missing
    /// episodes are created as empty placeholders.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_show_match(
        &self,
        files: &[ShowFile],
        scrape: &ShowScrape,
        origin: MatchOrigin,
    ) -> Result<MatchOutcome<Show>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let mut entries: Vec<&ShowFile> = Vec::new();
        let mut seen_files: HashSet<u64> = HashSet::new();
        for entry in files {
            if seen_files.insert(entry.file_id) {
                entries.push(entry);
            }
        }
        if entries.is_empty() {
            let item =
                match find_show_by_external_ids(&tx, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
                    Some(id) => {
                        update_show_from_scrape_if_allowed(&tx, id, scrape, origin, now)?;
                        load_show(&tx, id)?
                    }
                    None => None,
                };
            if item.is_some() {
                bump_revision(&tx)?;
            }
            tx.commit()?;
            return Ok(MatchOutcome {
                item,
                linked: Vec::new(),
                skipped: Vec::new(),
            });
        }

        let mut eligible: Vec<&ShowFile> = Vec::new();
        let mut skipped: Vec<u64> = Vec::new();
        for entry in &entries {
            if !file_eligible_for_origin(&tx, entry.file_id, origin)? {
                push_unique(&mut skipped, entry.file_id);
                continue;
            }
            if origin == MatchOrigin::Auto && entry.episode_numbers.is_empty() {
                // An auto entry with no episode numbers is ignored instead of
                // detaching the file from its existing show.
                push_unique(&mut skipped, entry.file_id);
                continue;
            }
            eligible.push(entry);
        }
        if eligible.is_empty() {
            let item =
                match find_show_by_external_ids(&tx, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
                    Some(id) => {
                        update_show_from_scrape_if_allowed(&tx, id, scrape, origin, now)?;
                        load_show(&tx, id)?
                    }
                    None => None,
                };
            if item.is_some() {
                bump_revision(&tx)?;
            }
            tx.commit()?;
            return Ok(MatchOutcome {
                item,
                linked: Vec::new(),
                skipped,
            });
        }

        let identity_files: Vec<u64> = eligible
            .iter()
            .filter(|entry| !entry.episode_numbers.is_empty())
            .map(|entry| entry.file_id)
            .collect();
        let has_show_files = !identity_files.is_empty();
        let show_id = if has_show_files {
            match find_show_identity(&tx, scrape, &identity_files, origin)? {
                Some(id) => {
                    update_show_from_scrape_if_allowed(&tx, id, scrape, origin, now)?;
                    Some(id)
                }
                None => Some(insert_show(&tx, scrape, origin, now)?),
            }
        } else {
            match find_show_by_external_ids(&tx, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
                Some(id) => {
                    update_show_from_scrape_if_allowed(&tx, id, scrape, origin, now)?;
                    Some(id)
                }
                None => None,
            }
        };

        // Resolve every target placeholder before changing any association so
        // swapped episode numbers keep their metadata in place.
        let mut changes: Vec<(u64, FileTarget)> = Vec::new();
        let mut skipped_files = skipped;
        for entry in &eligible {
            let target = if entry.episode_numbers.is_empty() {
                // Only manual entries reach here: explicit detach.
                FileTarget::None
            } else if let Some(show_id) = show_id {
                let ids = ensure_episode_placeholders(
                    &tx,
                    show_id,
                    entry.season_number,
                    &entry.episode_numbers,
                    now,
                )?;
                FileTarget::Episodes(ids)
            } else {
                FileTarget::None
            };
            changes.push((entry.file_id, target));
        }
        let outcome = apply_links_batch_in_tx(&tx, &changes, origin)?;
        let mut linked = Vec::new();
        for id in outcome.linked {
            push_unique(&mut linked, id);
        }
        for id in outcome.skipped {
            push_unique(&mut skipped_files, id);
        }
        let item = match show_id {
            Some(id) => load_show(&tx, id)?,
            None => None,
        };
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(MatchOutcome {
            item,
            linked,
            skipped: skipped_files,
        })
    }

    /// Writes scraped season metadata without touching files.
    ///
    /// Missing fields in the new scrape preserve existing values.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_season_scrape(
        &self,
        show_id: u64,
        scrape: &SeasonScrape,
    ) -> Result<Season, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let exists: Option<i64> = tx
            .query_row(
                "SELECT id FROM shows WHERE id = ?1",
                params![show_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::NotFound {
                entity: "show",
                id: show_id,
            });
        }
        let new_title = non_empty(scrape.title.as_deref());
        let new_overview = non_empty(scrape.overview.as_deref());
        let existing: Option<(i64, Option<String>, Option<String>)> = tx
            .query_row(
                "SELECT id, title, overview FROM seasons
                 WHERE show_id = ?1 AND season_number = ?2",
                params![show_id as i64, scrape.season_number as i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((season_id, old_title, old_overview)) = &existing {
            let effective_title = new_title.map(str::to_string).or_else(|| old_title.clone());
            let effective_overview = new_overview
                .map(str::to_string)
                .or_else(|| old_overview.clone());
            if effective_title == *old_title
                && effective_overview == *old_overview
                && scrape.images.is_empty()
            {
                let sql = format!("SELECT {SEASON_COLUMNS} FROM seasons WHERE id = ?1");
                let season =
                    tx.query_row(&sql, params![season_id], |row| season_from_row(row, 0))?;
                tx.commit()?;
                return Ok(season);
            }
        }
        tx.execute(
            "INSERT INTO seasons (show_id, season_number, title, overview)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(show_id, season_number) DO UPDATE SET
                title = CASE
                    WHEN excluded.title IS NULL OR trim(excluded.title) = '' THEN seasons.title
                    ELSE excluded.title
                END,
                overview = CASE
                    WHEN excluded.overview IS NULL OR trim(excluded.overview) = '' THEN seasons.overview
                    ELSE excluded.overview
                END",
            params![
                show_id as i64,
                scrape.season_number as i64,
                new_title,
                new_overview,
            ],
        )?;
        let season_id: i64 = tx.query_row(
            "SELECT id FROM seasons WHERE show_id = ?1 AND season_number = ?2",
            params![show_id as i64, scrape.season_number as i64],
            |row| row.get(0),
        )?;
        save_images_on(&tx, MediaRef::Season(season_id as u64), &scrape.images, now)?;
        let sql = format!("SELECT {SEASON_COLUMNS} FROM seasons WHERE id = ?1");
        let season = tx.query_row(&sql, params![season_id], |row| season_from_row(row, 0))?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(season)
    }

    /// Writes scraped episode metadata without touching files.
    ///
    /// Missing fields in the new scrape preserve existing values. Episodes
    /// have no manual match state.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_episode_scrape(
        &self,
        show_id: u64,
        season_number: u32,
        scrape: &EpisodeScrape,
    ) -> Result<Episode, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let show_exists: Option<i64> = tx
            .query_row(
                "SELECT id FROM shows WHERE id = ?1",
                params![show_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if show_exists.is_none() {
            return Err(StorageError::NotFound {
                entity: "show",
                id: show_id,
            });
        }
        tx.execute(
            "INSERT OR IGNORE INTO seasons (show_id, season_number) VALUES (?1, ?2)",
            params![show_id as i64, season_number as i64],
        )?;
        let season_id: i64 = tx.query_row(
            "SELECT id FROM seasons WHERE show_id = ?1 AND season_number = ?2",
            params![show_id as i64, season_number as i64],
            |row| row.get(0),
        )?;
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM episodes
                 WHERE show_id = ?1 AND season_number = ?2 AND episode_number = ?3",
                params![
                    show_id as i64,
                    season_number as i64,
                    scrape.episode_number as i64,
                ],
                |row| row.get(0),
            )
            .optional()?;
        let mut changed_any = false;
        let episode_id = if let Some(episode_id) = existing {
            struct ExistingEpisode {
                title: String,
                original_title: Option<String>,
                overview: Option<String>,
                runtime_ms: Option<i64>,
                rating: Option<f64>,
                tmdb_id: Option<i64>,
            }
            let old = tx.query_row(
                "SELECT title, original_title, overview, runtime_ms, rating, tmdb_id
                     FROM episodes WHERE id = ?1",
                params![episode_id],
                |row| {
                    Ok(ExistingEpisode {
                        title: row.get(0)?,
                        original_title: row.get(1)?,
                        overview: row.get(2)?,
                        runtime_ms: row.get(3)?,
                        rating: row.get(4)?,
                        tmdb_id: row.get(5)?,
                    })
                },
            )?;
            let allowed = !(old.tmdb_id.is_some() && scrape.tmdb_id.is_none());
            if allowed {
                let title = if scrape.title.trim().is_empty() {
                    old.title.clone()
                } else {
                    scrape.title.clone()
                };
                let original_title = non_empty(scrape.original_title.as_deref())
                    .map(str::to_string)
                    .or_else(|| old.original_title.clone());
                let overview = non_empty(scrape.overview.as_deref())
                    .map(str::to_string)
                    .or_else(|| old.overview.clone());
                let runtime_ms = scrape.runtime_ms.map(|v| v as i64).or(old.runtime_ms);
                let rating = scrape.rating.or(old.rating);
                let tmdb_id = scrape.tmdb_id.map(|v| v as i64).or(old.tmdb_id);
                let status = if tmdb_id.is_some() {
                    MatchStatus::Auto
                } else {
                    MatchStatus::Unmatched
                };
                let metadata_changed = title != old.title
                    || original_title != old.original_title
                    || overview != old.overview
                    || runtime_ms != old.runtime_ms
                    || rating != old.rating
                    || tmdb_id != old.tmdb_id;
                if metadata_changed {
                    tx.execute(
                        "UPDATE episodes SET
                            title = ?1, original_title = ?2, overview = ?3,
                            runtime_ms = ?4, rating = ?5, tmdb_id = ?6,
                            match_status = ?7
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
                    changed_any = true;
                }
                if !scrape.people.is_empty() {
                    replace_credits_on(&tx, "episode", episode_id as u64, &scrape.people)?;
                    changed_any = true;
                }
                if !scrape.images.is_empty() {
                    save_images_on(
                        &tx,
                        MediaRef::Episode(episode_id as u64),
                        &scrape.images,
                        now,
                    )?;
                    changed_any = true;
                }
            }
            episode_id as u64
        } else {
            let status = if scrape.tmdb_id.is_some() {
                MatchStatus::Auto
            } else {
                MatchStatus::Unmatched
            };
            let title = if scrape.title.trim().is_empty() {
                ""
            } else {
                scrape.title.as_str()
            };
            tx.execute(
                "INSERT INTO episodes (
                    show_id, season_id, season_number, episode_number,
                    title, original_title, overview, runtime_ms, rating,
                    tmdb_id, match_status, added_at_epoch_sec
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    show_id as i64,
                    season_id,
                    season_number as i64,
                    scrape.episode_number as i64,
                    title,
                    non_empty(scrape.original_title.as_deref()),
                    non_empty(scrape.overview.as_deref()),
                    scrape.runtime_ms.map(|v| v as i64),
                    scrape.rating,
                    scrape.tmdb_id.map(|v| v as i64),
                    match_status_str(status),
                    now,
                ],
            )?;
            let id = tx.last_insert_rowid() as u64;
            if !scrape.people.is_empty() {
                replace_credits_on(&tx, "episode", id, &scrape.people)?;
            }
            save_images_on(&tx, MediaRef::Episode(id), &scrape.images, now)?;
            changed_any = true;
            id
        };
        let episode = load_episode(&tx, episode_id)?.ok_or(StorageError::NotFound {
            entity: "episode",
            id: episode_id,
        })?;
        if changed_any {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(episode)
    }

    /// Returns movies, shows, episodes and files that still need matching.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_unmatched_media(&self) -> Result<UnmatchedItems, StorageError> {
        let conn = self.read_conn()?;
        let server_sources = "('jellyfin', 'emby', 'plex')";
        let movies = {
            let sql = format!(
                "SELECT {MOVIE_COLUMNS} FROM movies m
                 WHERE m.match_status = 'unmatched'
                   AND m.tmdb_id IS NULL AND (m.imdb_id IS NULL OR trim(m.imdb_id) = '')
                   AND {MOVIE_VISIBLE_M}
                   AND EXISTS (
                       SELECT 1 FROM movie_files mf
                       JOIN library_files lf ON lf.id = mf.file_id
                       JOIN sources src ON src.id = lf.source_id
                       WHERE mf.movie_id = m.id AND src.kind NOT IN {server_sources}
                   )
                 ORDER BY m.id"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |row| movie_from_row(row, 0))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            for movie in &mut list {
                movie.genres = load_movie_genres(&conn, movie.id)?;
            }
            list
        };
        let shows = {
            let sql = format!(
                "SELECT {SHOW_COLUMNS} FROM shows s
                 WHERE s.match_status = 'unmatched'
                   AND s.tmdb_id IS NULL AND (s.imdb_id IS NULL OR trim(s.imdb_id) = '')
                   AND {SHOW_VISIBLE_S}
                   AND EXISTS (
                       SELECT 1 FROM episodes e
                       JOIN episode_files ef ON ef.episode_id = e.id
                       JOIN library_files lf ON lf.id = ef.file_id
                       JOIN sources src ON src.id = lf.source_id
                       WHERE e.show_id = s.id AND src.kind NOT IN {server_sources}
                   )
                 ORDER BY s.id"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |row| show_from_row(row, 0))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            for show in &mut list {
                show.genres = load_show_genres(&conn, show.id)?;
            }
            list
        };
        let episodes = {
            let sql = format!(
                "SELECT {EPISODE_COLUMNS} FROM episodes e
                 WHERE e.episode_number > 0
                   AND EXISTS (
                       SELECT 1 FROM shows s
                       WHERE s.id = e.show_id
                         AND s.tmdb_id IS NULL
                         AND (s.imdb_id IS NULL OR trim(s.imdb_id) = '')
                   )
                   AND {EPISODE_VISIBLE_E}
                   AND EXISTS (
                       SELECT 1 FROM episode_files ef
                       JOIN library_files lf ON lf.id = ef.file_id
                       JOIN sources src ON src.id = lf.source_id
                       WHERE ef.episode_id = e.id AND src.kind NOT IN {server_sources}
                   )
                 ORDER BY e.id"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |row| episode_from_row(row, 0))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        let files = {
            let sql = format!(
                "SELECT {FILE_COLUMNS} FROM library_files lf
                 WHERE lf.match_state = 'auto'
                   AND lf.source_id IN (
                       SELECT id FROM sources WHERE kind NOT IN {server_sources}
                   )
                   AND NOT EXISTS (SELECT 1 FROM movie_files mf WHERE mf.file_id = lf.id)
                   AND NOT EXISTS (SELECT 1 FROM episode_files ef WHERE ef.file_id = lf.id)
                 ORDER BY lf.id"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |row| file_from_row(row, 0))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        Ok(UnmatchedItems {
            movies,
            shows,
            episodes,
            files,
        })
    }
}
