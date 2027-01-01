use super::*;

/// Writes a movie match inside an existing transaction without committing or
/// bumping the revision. Returns whether anything was created or linked.
pub(crate) fn write_movie_match_in_tx(
    conn: &Connection,
    files: &[(u64, Option<u32>)],
    scrape: &MovieScrape,
    origin: MatchOrigin,
    now: i64,
) -> Result<(MatchOutcome<Movie>, bool), StorageError> {
    let mut unique_files = Vec::new();
    let mut part_by_file: std::collections::HashMap<u64, Option<u32>> =
        std::collections::HashMap::new();
    for (file_id, part) in files {
        push_unique(&mut unique_files, *file_id);
        part_by_file.insert(*file_id, *part);
    }
    if unique_files.is_empty() {
        let item =
            match find_movie_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
                Some(id) => {
                    update_movie_from_scrape_if_allowed(conn, id, scrape, origin, now)?;
                    load_movie(conn, id)?
                }
                None => None,
            };
        return Ok((
            MatchOutcome {
                item,
                linked: Vec::new(),
                skipped: Vec::new(),
            },
            false,
        ));
    }
    let mut eligible = Vec::new();
    let mut skipped = Vec::new();
    for file_id in &unique_files {
        if file_eligible_for_origin(conn, *file_id, origin)? {
            eligible.push(*file_id);
        } else {
            skipped.push(*file_id);
        }
    }
    if eligible.is_empty() {
        let item =
            match find_movie_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
                Some(id) => {
                    update_movie_from_scrape_if_allowed(conn, id, scrape, origin, now)?;
                    load_movie(conn, id)?
                }
                None => None,
            };
        return Ok((
            MatchOutcome {
                item,
                linked: Vec::new(),
                skipped,
            },
            false,
        ));
    }
    let existing = find_movie_identity(conn, scrape, &eligible, origin)?;
    let movie_id = match existing {
        Some(id) => {
            update_movie_from_scrape_if_allowed(conn, id, scrape, origin, now)?;
            id
        }
        None => insert_movie(conn, scrape, origin, now)?,
    };
    let outcome = apply_links_in_tx(conn, &unique_files, &FileTarget::Movie(movie_id), origin)?;
    for file_id in &outcome.linked {
        let part = part_by_file.get(file_id).copied().flatten();
        crate::links::set_movie_part_in_tx(conn, *file_id, part)?;
    }
    let item = load_movie(conn, movie_id)?;
    let changed = !outcome.linked.is_empty() || existing.is_none();
    Ok((
        MatchOutcome {
            item,
            linked: outcome.linked,
            skipped: outcome.skipped,
        },
        changed,
    ))
}

/// Writes a show match inside an existing transaction without committing or
/// bumping the revision.
pub(crate) fn write_show_match_in_tx(
    conn: &Connection,
    files: &[ShowFile],
    scrape: &ShowScrape,
    origin: MatchOrigin,
    by_name: Option<crate::ShowByName>,
    now: i64,
) -> Result<(MatchOutcome<Show>, bool), StorageError> {
    let mut entries: Vec<&ShowFile> = Vec::new();
    let mut seen_files: HashSet<u64> = HashSet::new();
    for entry in files {
        if seen_files.insert(entry.file_id) {
            entries.push(entry);
        }
    }
    if entries.is_empty() {
        let item = match find_show_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref())?
        {
            Some(id) => {
                update_show_from_scrape_if_allowed(conn, id, scrape, origin, now)?;
                load_show(conn, id)?
            }
            None => None,
        };
        return Ok((
            MatchOutcome {
                item,
                linked: Vec::new(),
                skipped: Vec::new(),
            },
            false,
        ));
    }
    let mut states: HashMap<u64, String> = HashMap::new();
    {
        let mut ids: Vec<u64> = entries.iter().map(|entry| entry.file_id).collect();
        ids.sort_unstable();
        ids.dedup();
        for chunk in ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let sql = format!("SELECT id, match_state FROM files WHERE id IN ({placeholders})");
            let mut values: Vec<rusqlite::types::Value> = Vec::new();
            for id in chunk {
                values.push(rusqlite::types::Value::Integer(*id as i64));
            }
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
                Ok((
                    row.get::<_, i64>(0)?.max(0) as u64,
                    row.get::<_, String>(1)?,
                ))
            })?;
            for row in rows {
                let (id, state) = row?;
                states.insert(id, state);
            }
        }
    }
    let mut eligible: Vec<&ShowFile> = Vec::new();
    let mut skipped: Vec<u64> = Vec::new();
    for entry in &entries {
        let eligible_state = states
            .get(&entry.file_id)
            .is_some_and(|state| !(origin == MatchOrigin::Auto && state == "manual"));
        if !eligible_state {
            push_unique(&mut skipped, entry.file_id);
            continue;
        }
        if origin == MatchOrigin::Auto && entry.episode_numbers.is_empty() {
            push_unique(&mut skipped, entry.file_id);
            continue;
        }
        eligible.push(entry);
    }
    if eligible.is_empty() {
        let item = match find_show_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref())?
        {
            Some(id) => {
                update_show_from_scrape_if_allowed(conn, id, scrape, origin, now)?;
                load_show(conn, id)?
            }
            None => None,
        };
        return Ok((
            MatchOutcome {
                item,
                linked: Vec::new(),
                skipped,
            },
            false,
        ));
    }
    let identity_files: Vec<u64> = eligible
        .iter()
        .filter(|entry| !entry.episode_numbers.is_empty())
        .map(|entry| entry.file_id)
        .collect();
    let has_show_files = !identity_files.is_empty();
    let show_id = if has_show_files {
        let found = match by_name {
            Some(by_name) => find_named_show(conn, scrape, by_name, &identity_files, origin)?,
            None => find_show_identity(conn, scrape, &identity_files, origin)?,
        };
        match found {
            Some(id) => {
                update_show_from_scrape_if_allowed(conn, id, scrape, origin, now)?;
                Some(id)
            }
            None => Some(insert_show(conn, scrape, origin, now)?),
        }
    } else {
        match find_show_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
            Some(id) => {
                update_show_from_scrape_if_allowed(conn, id, scrape, origin, now)?;
                Some(id)
            }
            None => None,
        }
    };
    let mut changes: Vec<(u64, FileTarget)> = Vec::new();
    let mut skipped_files = skipped;
    let mut season_ids: HashMap<(u64, u32), i64> = HashMap::new();
    for entry in &eligible {
        let target = if entry.episode_numbers.is_empty() {
            FileTarget::None
        } else if let Some(show_id) = show_id {
            // The same file under a server may number its episode otherwise.
            let mut ids = match origin {
                MatchOrigin::Auto => super::same_file_episodes(conn, entry.file_id, show_id)?,
                MatchOrigin::Manual => Vec::new(),
            };
            if ids.is_empty() {
                let season_id = if let Some(id) = season_ids.get(&(show_id, entry.season_number)) {
                    *id
                } else {
                    conn.execute(
                        "INSERT OR IGNORE INTO seasons (show_id, season_number) VALUES (?1, ?2)",
                        params![show_id as i64, entry.season_number as i64],
                    )?;
                    let id: i64 = conn.query_row(
                        "SELECT id FROM seasons WHERE show_id = ?1 AND season_number = ?2",
                        params![show_id as i64, entry.season_number as i64],
                        |row| row.get(0),
                    )?;
                    season_ids.insert((show_id, entry.season_number), id);
                    id
                };
                ids = crate::links::ensure_episode_placeholders_in_season(
                    conn,
                    show_id,
                    entry.season_number,
                    season_id,
                    &entry.episode_numbers,
                    now,
                )?;
            }
            FileTarget::Episodes(ids)
        } else {
            FileTarget::None
        };
        changes.push((entry.file_id, target));
    }
    let outcome = apply_links_batch_in_tx(conn, &changes, origin)?;
    let mut linked = Vec::new();
    for id in outcome.linked {
        push_unique(&mut linked, id);
    }
    for id in outcome.skipped {
        push_unique(&mut skipped_files, id);
    }
    let item = match show_id {
        Some(id) => load_show(conn, id)?,
        None => None,
    };
    let changed = !linked.is_empty() || (item.is_some() && has_show_files);
    Ok((
        MatchOutcome {
            item,
            linked,
            skipped: skipped_files,
        },
        changed,
    ))
}

pub(crate) fn write_season_scrape_in_tx(
    conn: &Connection,
    show_id: u64,
    scrape: &SeasonScrape,
    now: i64,
) -> Result<bool, StorageError> {
    let exists: Option<i64> = conn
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
    let existing: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT title, overview FROM seasons
             WHERE show_id = ?1 AND season_number = ?2",
            params![show_id as i64, scrape.season_number as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((old_title, old_overview)) = &existing {
        let effective_title = new_title.map(str::to_string).or_else(|| old_title.clone());
        let effective_overview = new_overview
            .map(str::to_string)
            .or_else(|| old_overview.clone());
        if effective_title == *old_title
            && effective_overview == *old_overview
            && scrape.images.is_empty()
        {
            return Ok(false);
        }
    }
    conn.execute(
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
    let season_id: i64 = conn.query_row(
        "SELECT id FROM seasons WHERE show_id = ?1 AND season_number = ?2",
        params![show_id as i64, scrape.season_number as i64],
        |row| row.get(0),
    )?;
    save_images_on(
        conn,
        MediaRef::Season(season_id as u64),
        &scrape.images,
        now,
    )?;
    Ok(true)
}

#[allow(clippy::type_complexity)]
pub(crate) fn write_episode_scrape_in_tx(
    conn: &Connection,
    show_id: u64,
    season_number: u32,
    scrape: &EpisodeScrape,
    now: i64,
) -> Result<(u64, bool), StorageError> {
    conn.execute(
        "INSERT OR IGNORE INTO seasons (show_id, season_number) VALUES (?1, ?2)",
        params![show_id as i64, season_number as i64],
    )?;
    let season_id: i64 = conn.query_row(
        "SELECT id FROM seasons WHERE show_id = ?1 AND season_number = ?2",
        params![show_id as i64, season_number as i64],
        |row| row.get(0),
    )?;
    let existing: Option<i64> = conn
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
        let old: (
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<f64>,
            Option<i64>,
        ) = conn.query_row(
            "SELECT title, original_title, overview, runtime_ms, rating, tmdb_id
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
                ))
            },
        )?;
        let allowed = !(old.5.is_some() && scrape.tmdb_id.is_none());
        if allowed {
            let title = if scrape.title.trim().is_empty() {
                old.0.clone()
            } else {
                scrape.title.clone()
            };
            let original_title = non_empty(scrape.original_title.as_deref())
                .map(str::to_string)
                .or_else(|| old.1.clone());
            let overview = non_empty(scrape.overview.as_deref())
                .map(str::to_string)
                .or_else(|| old.2.clone());
            let runtime_ms = scrape.runtime_ms.map(|v| v as i64).or(old.3);
            let rating = scrape.rating.or(old.4);
            let tmdb_id = scrape.tmdb_id.map(|v| v as i64).or(old.5);
            let status = if tmdb_id.is_some() {
                MatchStatus::Auto
            } else {
                MatchStatus::Unmatched
            };
            let metadata_changed = title != old.0
                || original_title != old.1
                || overview != old.2
                || runtime_ms != old.3
                || rating != old.4
                || tmdb_id != old.5;
            if metadata_changed {
                conn.execute(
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
                replace_credits_on(conn, "episode", episode_id as u64, &scrape.people)?;
                changed_any = true;
            }
            if !scrape.images.is_empty() {
                save_images_on(
                    conn,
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
        conn.execute(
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
        let id = conn.last_insert_rowid() as u64;
        if !scrape.people.is_empty() {
            replace_credits_on(conn, "episode", id, &scrape.people)?;
        }
        save_images_on(conn, MediaRef::Episode(id), &scrape.images, now)?;
        changed_any = true;
        id
    };
    Ok((episode_id, changed_any))
}
