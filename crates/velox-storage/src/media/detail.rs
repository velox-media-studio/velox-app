use super::*;
use crate::quality::{badges_by_file, best_badges};

impl VeloxDatabase {
    /// Returns complete file information including tracks and source state.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_file_detail(&self, file_id: u64) -> Result<Option<FileDetail>, StorageError> {
        let conn = self.read_conn()?;
        let qualified_columns = FILE_COLUMNS
            .split(", ")
            .map(|column| format!("f.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {qualified_columns}, s.name, s.available
             FROM files f
             JOIN sources s ON s.id = f.source_id
             WHERE f.id = ?1 AND s.removed_at_epoch_sec IS NULL"
        );
        let found = conn
            .query_row(&sql, params![file_id as i64], |row| {
                let file = file_from_row(row, 0)?;
                let source_name: String = row.get(FILE_COLUMN_COUNT)?;
                let source_available = row.get::<_, i64>(FILE_COLUMN_COUNT + 1)? != 0;
                let probed_bit_rate = row
                    .get::<_, Option<i64>>(14)?
                    .filter(|value| *value > 0)
                    .map(|value| value as u64);
                let has_atmos = row.get::<_, i64>(15)? != 0;
                Ok(FileDetail {
                    available: file.missing_since_epoch_sec.is_none() && source_available,
                    folder: folder_of_locator(file.shown_path()).to_string(),
                    file_name: file_name_of_locator(file.shown_path()).to_string(),
                    resolution: resolution_bucket(file.metadata.width, file.metadata.height),
                    bit_rate_bps: effective_bit_rate(
                        file.metadata.size_bytes,
                        file.metadata.duration_ms,
                        probed_bit_rate,
                    ),
                    has_atmos,
                    badges: Vec::new(),
                    source_name,
                    source_available,
                    tracks: Vec::new(),
                    file,
                })
            })
            .optional()?;
        let Some(mut detail) = found else {
            return Ok(None);
        };
        detail.tracks = crate::tracks::load_tracks(&conn, file_id)?;
        detail.badges = badges_by_file(&conn, &[file_id])?
            .remove(&file_id)
            .unwrap_or_default();
        Ok(Some(detail))
    }

    /// Returns a movie with all library versions, credits, images and
    /// aggregated progress.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_movie_detail(&self, movie_id: u64) -> Result<Option<MovieDetail>, StorageError> {
        let conn = self.read_conn()?;
        let movie = match load_movie(&conn, movie_id)? {
            Some(movie) => movie,
            None => return Ok(None),
        };
        let mut versions = {
            let qualified_columns = FILE_COLUMNS
                .split(", ")
                .map(|column| format!("lf.{column}"))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT {qualified_columns}, s.name, s.available, mf.part
                 FROM movie_files mf
                 JOIN library_files lf ON lf.id = mf.file_id
                 JOIN sources s ON s.id = lf.source_id
                 WHERE mf.movie_id = ?1
                 ORDER BY mf.added_at_epoch_sec ASC, mf.part IS NULL ASC, mf.part ASC, lf.id ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![movie_id as i64], |row| {
                let file = file_from_row(row, 0)?;
                let source_name: String = row.get(FILE_COLUMN_COUNT)?;
                let source_available = row.get::<_, i64>(FILE_COLUMN_COUNT + 1)? != 0;
                let part = row
                    .get::<_, Option<i64>>(FILE_COLUMN_COUNT + 2)?
                    .map(|value| value.max(0) as u32);
                let bit_rate_bps = row
                    .get::<_, Option<i64>>(14)?
                    .filter(|value| *value > 0)
                    .map(|value| value as u64);
                let has_atmos = row.get::<_, i64>(15)? != 0;
                let manual_link = file.match_state == velox_model::library::FileMatchState::Manual;
                let available = file.missing_since_epoch_sec.is_none() && source_available;
                Ok((
                    file,
                    source_name,
                    source_available,
                    available,
                    manual_link,
                    bit_rate_bps,
                    has_atmos,
                    part,
                ))
            })?;
            let mut list = Vec::new();
            for row in rows {
                let (
                    file,
                    source_name,
                    source_available,
                    available,
                    manual_link,
                    probed_bit_rate,
                    has_atmos,
                    part,
                ) = row?;
                let folder = folder_of_locator(file.shown_path()).to_string();
                let file_name = file_name_of_locator(file.shown_path()).to_string();
                let resolution = resolution_bucket(file.metadata.width, file.metadata.height);
                let bit_rate_bps = effective_bit_rate(
                    file.metadata.size_bytes,
                    file.metadata.duration_ms,
                    probed_bit_rate,
                );
                list.push(MovieVersion {
                    file,
                    part,
                    source_name,
                    source_available,
                    available,
                    manual_link,
                    resume_position_ms: None,
                    file_name,
                    folder,
                    resolution,
                    has_atmos,
                    bit_rate_bps,
                    tracks: Vec::new(),
                    badges: Vec::new(),
                });
            }
            list
        };
        let file_ids: Vec<u64> = versions.iter().map(|version| version.file.id).collect();
        let tracks = load_tracks_for_files(&conn, &file_ids)?;
        let mut badges = badges_by_file(&conn, &file_ids)?;
        for version in &mut versions {
            version.badges = badges.remove(&version.file.id).unwrap_or_default();
            version.resume_position_ms =
                resume_position_on(&conn, version.file.id)?.map(|position| position.position_ms);
            version.tracks = tracks.get(&version.file.id).cloned().unwrap_or_default();
        }
        let people = load_credits(&conn, "movie", movie_id)?;
        let progress = load_movie_progress(&conn, movie_id)?;
        let play_states: HashMap<u64, (Option<i64>, i64)> = {
            let mut map = HashMap::new();
            let mut stmt = conn.prepare(
                "SELECT ps.file_id, ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
                 FROM movie_files mf
                 JOIN play_states ps ON ps.file_id = mf.file_id
                 WHERE mf.movie_id = ?1",
            )?;
            let rows = stmt.query_map(params![movie_id as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    (row.get::<_, Option<i64>>(1)?, row.get::<_, i64>(2)?),
                ))
            })?;
            for row in rows {
                let (file_id, value) = row?;
                map.insert(file_id, value);
            }
            map
        };
        let candidates: Vec<FileCandidate> = versions
            .iter()
            .map(|version| {
                let (last_played_at, updated_at) = play_states
                    .get(&version.file.id)
                    .copied()
                    .unwrap_or((None, 0));
                FileCandidate {
                    file_id: version.file.id,
                    available: version.available,
                    resolution: version.resolution,
                    hdr_format: version.file.metadata.hdr_format,
                    bit_rate_bps: version.bit_rate_bps,
                    last_played_at,
                    updated_at,
                    duration_ms: version.file.metadata.duration_ms,
                }
            })
            .collect();
        let default_version = choose_file(&candidates).and_then(|chosen| {
            versions
                .iter()
                .find(|version| version.file.id == chosen.file_id)
        });
        let watched = progress.as_ref().is_some_and(|value| value.watched);
        let action = match default_version {
            Some(version) => Some(play_action_for(
                &conn,
                version.file.id,
                version.available,
                watched,
            )?),
            None => None,
        };
        let default_file_id = action.as_ref().map(|value| value.file_id);
        let art = load_art_refs(
            &conn,
            &[
                (MediaRef::Movie(movie_id), ImageKind::Poster),
                (MediaRef::Movie(movie_id), ImageKind::Backdrop),
                (MediaRef::Movie(movie_id), ImageKind::Logo),
            ],
        )?;
        let poster = art
            .get(&(MediaRef::Movie(movie_id), ImageKind::Poster))
            .cloned();
        let backdrop = art
            .get(&(MediaRef::Movie(movie_id), ImageKind::Backdrop))
            .cloned();
        let logo = art
            .get(&(MediaRef::Movie(movie_id), ImageKind::Logo))
            .cloned();
        Ok(Some(MovieDetail {
            movie,
            versions,
            people,
            progress,
            poster,
            backdrop,
            logo,
            default_file_id,
            action,
        }))
    }

    /// Returns a show with seasons, visible episodes, progress, images,
    /// next-up state and credits.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_show_detail(&self, show_id: u64) -> Result<Option<ShowDetail>, StorageError> {
        let conn = self.read_conn()?;
        let show = match load_show(&conn, show_id)? {
            Some(show) => show,
            None => return Ok(None),
        };
        let seasons: Vec<Season> = {
            let sql = format!(
                "SELECT {SEASON_COLUMNS} FROM seasons WHERE show_id = ?1 ORDER BY season_number ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![show_id as i64], |row| season_from_row(row, 0))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        let episodes: Vec<Episode> = {
            let sql = format!(
                "SELECT {EPISODE_COLUMNS} FROM episodes e
                 WHERE e.show_id = ?1 AND {EPISODE_VISIBLE_E}
                 ORDER BY e.season_number ASC, e.episode_number ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![show_id as i64], |row| episode_from_row(row, 0))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        let progress_by_episode = load_show_episode_progress(&conn, show_id)?;
        struct EpisodeFile {
            file_id: u64,
            locator: String,
            duration_ms: Option<u64>,
            source_name: String,
            source_available: bool,
            source_id: u64,
            size_bytes: u64,
            has_atmos: bool,
            candidate: FileCandidate,
        }
        let mut files_by_episode: HashMap<u64, Vec<EpisodeFile>> = HashMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT ef.episode_id, lf.id,
                        CASE WHEN lf.display_name != '' THEN lf.display_name ELSE lf.locator END,
                        lf.duration_ms, s.name, s.available,
                        lf.width, lf.height, lf.hdr_format, lf.bit_rate_bps, lf.size_bytes,
                        ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec,
                        lf.source_id, lf.has_atmos
                 FROM episodes e
                 CROSS JOIN episode_files ef ON ef.episode_id = e.id
                 CROSS JOIN library_files lf ON lf.id = ef.file_id
                 CROSS JOIN sources s ON s.id = lf.source_id
                 LEFT JOIN play_states ps ON ps.file_id = lf.id
                 WHERE e.show_id = ?1
                 ORDER BY ef.episode_id ASC, lf.id ASC",
            )?;
            let rows = stmt.query_map(params![show_id as i64], |row| {
                let width = row.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u32);
                let height = row.get::<_, Option<i64>>(7)?.map(|v| v.max(0) as u32);
                let hdr_raw: Option<String> = row.get(8)?;
                let hdr_format = hdr_raw.as_deref().and_then(crate::util::hdr_from_str);
                let probed = row
                    .get::<_, Option<i64>>(9)?
                    .filter(|v| *v > 0)
                    .map(|v| v as u64);
                let size_bytes = row.get::<_, i64>(10)?.max(0) as u64;
                let duration_ms = row
                    .get::<_, Option<i64>>(3)?
                    .filter(|value| *value > 0)
                    .map(|value| value as u64);
                let file_id = row.get::<_, i64>(1)? as u64;
                let available = row.get::<_, i64>(5)? != 0;
                let last_played = row.get::<_, Option<i64>>(11)?;
                let updated = row.get::<_, Option<i64>>(12)?.unwrap_or(0);
                let candidate = FileCandidate {
                    file_id,
                    available,
                    resolution: velox_model::library::resolution_bucket(width, height),
                    hdr_format,
                    bit_rate_bps: effective_bit_rate(size_bytes, duration_ms, probed),
                    last_played_at: last_played,
                    updated_at: updated,
                    duration_ms,
                };
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    EpisodeFile {
                        file_id,
                        locator: row.get(2)?,
                        duration_ms,
                        source_name: row.get(4)?,
                        source_available: available,
                        source_id: row.get::<_, i64>(13)? as u64,
                        size_bytes,
                        has_atmos: row.get::<_, i64>(14)? != 0,
                        candidate,
                    },
                ))
            })?;
            for row in rows {
                let (episode_id, file) = row?;
                files_by_episode.entry(episode_id).or_default().push(file);
            }
        }
        let mut art_targets: Vec<(MediaRef, ImageKind)> = vec![
            (MediaRef::Show(show_id), ImageKind::Poster),
            (MediaRef::Show(show_id), ImageKind::Backdrop),
            (MediaRef::Show(show_id), ImageKind::Logo),
        ];
        for season in &seasons {
            art_targets.push((MediaRef::Season(season.id), ImageKind::Poster));
        }
        for episode in &episodes {
            art_targets.push((MediaRef::Episode(episode.id), ImageKind::Still));
        }
        let art = load_art_refs(&conn, &art_targets)?;

        let mut episodes_by_season: HashMap<u64, Vec<Episode>> = HashMap::new();
        for episode in episodes {
            episodes_by_season
                .entry(episode.season_id)
                .or_default()
                .push(episode);
        }
        let mut season_details = Vec::with_capacity(seasons.len());
        for season in seasons {
            let season_episodes = episodes_by_season.remove(&season.id).unwrap_or_default();
            if season_episodes.is_empty() {
                continue;
            }
            let mut episode_items = Vec::with_capacity(season_episodes.len());
            let mut watched_count = 0_u32;
            let mut current: Option<(i64, u32)> = None;
            for episode in season_episodes {
                let progress = progress_by_episode.get(&episode.id).cloned();
                if progress.as_ref().is_some_and(|value| value.watched) {
                    watched_count += 1;
                }
                if let Some(value) = progress.as_ref() {
                    let is_current = value.in_progress()
                        || (!value.watched && value.last_played_at_epoch_sec.is_some());
                    if is_current {
                        if let Some(last_played) = value.last_played_at_epoch_sec {
                            let key = (last_played, episode.episode_number);
                            if current.is_none_or(|existing| key > existing) {
                                current = Some(key);
                            }
                        }
                    }
                }
                let files = files_by_episode
                    .get(&episode.id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let candidates: Vec<FileCandidate> =
                    files.iter().map(|file| file.candidate.clone()).collect();
                let chosen = choose_file(&candidates).and_then(|selected| {
                    files.iter().find(|file| file.file_id == selected.file_id)
                });
                let available = chosen.is_some_and(|file| file.source_available);
                let (file_id, file_name, folder, source_name, source_available, duration_ms) =
                    match chosen {
                        Some(file) => (
                            Some(file.file_id),
                            Some(file_name_of_locator(&file.locator).to_string()),
                            Some(folder_of_locator(&file.locator).to_string()),
                            Some(file.source_name.clone()),
                            file.source_available,
                            file.duration_ms.or(episode.runtime_ms),
                        ),
                        None => (None, None, None, None, false, episode.runtime_ms),
                    };
                let still = art
                    .get(&(MediaRef::Episode(episode.id), ImageKind::Still))
                    .cloned();
                episode_items.push(EpisodeWithProgress {
                    episode,
                    progress,
                    available,
                    file_id,
                    file_name,
                    folder,
                    source_name,
                    source_available,
                    duration_ms,
                    still,
                    source_id: chosen.map(|file| file.source_id),
                    locator: chosen.map(|file| file.locator.clone()),
                    size_bytes: chosen.map(|file| file.size_bytes),
                    resolution: chosen.and_then(|file| file.candidate.resolution),
                    hdr_format: chosen.and_then(|file| file.candidate.hdr_format),
                    has_atmos: chosen.is_some_and(|file| file.has_atmos),
                    bit_rate_bps: chosen.and_then(|file| file.candidate.bit_rate_bps),
                    badges: Vec::new(),
                });
            }
            let episode_count = episode_items.len() as u32;
            let season_poster = art
                .get(&(MediaRef::Season(season.id), ImageKind::Poster))
                .cloned();
            season_details.push(SeasonDetail {
                season,
                episodes: episode_items,
                episode_count,
                watched_count,
                current_episode_number: current.map(|(_, number)| number),
                poster: season_poster,
            });
        }
        let people = load_credits(&conn, "show", show_id)?;
        let poster = art
            .get(&(MediaRef::Show(show_id), ImageKind::Poster))
            .cloned();
        let backdrop = art
            .get(&(MediaRef::Show(show_id), ImageKind::Backdrop))
            .cloned();
        let logo = art
            .get(&(MediaRef::Show(show_id), ImageKind::Logo))
            .cloned();
        let next_up = show_next_up(&conn, show_id)?;
        let chosen: Vec<u64> = season_details
            .iter()
            .flat_map(|season| season.episodes.iter().filter_map(|item| item.file_id))
            .collect();
        let badges = badges_by_file(&conn, &chosen)?;
        let main_file = next_up
            .as_ref()
            .filter(|next| next.action.available)
            .map(|next| next.action.file_id);
        let show_badges = match main_file.and_then(|id| badges.get(&id)) {
            Some(found) => found.clone(),
            None => {
                // Nothing to play: the best file of the whole show.
                let all: Vec<&EpisodeFile> = files_by_episode.values().flatten().collect();
                let ids: Vec<u64> = all.iter().map(|file| file.file_id).collect();
                let by_file = badges_by_file(&conn, &ids)?;
                let online = all.iter().any(|file| file.source_available);
                best_badges(
                    all.iter()
                        .filter(|file| file.source_available == online)
                        .filter_map(|file| by_file.get(&file.file_id)),
                )
                .cloned()
                .unwrap_or_default()
            }
        };
        for item in season_details
            .iter_mut()
            .flat_map(|s| s.episodes.iter_mut())
        {
            if let Some(id) = item.file_id {
                item.badges = badges.get(&id).cloned().unwrap_or_default();
            }
        }
        Ok(Some(ShowDetail {
            show,
            seasons: season_details,
            people,
            poster,
            backdrop,
            logo,
            next_up,
            badges: show_badges,
        }))
    }

    /// Returns the previous and next playable episodes relative to an episode.
    ///
    /// Episodes without library files are skipped. Season 0 specials only
    /// walk among specials and regular seasons only walk among regular
    /// episodes.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_adjacent_episodes(
        &self,
        episode_id: u64,
        file_id: Option<u64>,
    ) -> Result<Option<AdjacentEpisodes>, StorageError> {
        let conn = self.read_conn()?;
        let current = match load_episode(&conn, episode_id)? {
            Some(episode) => episode,
            None => return Ok(None),
        };
        let special = current.season_number == 0;
        let skip_file = file_id.map(|id| id as i64);
        let previous_sql = format!(
            "SELECT {EPISODE_COLUMNS} FROM episodes e
             WHERE e.show_id = ?1
               AND ((?4 = 1 AND e.season_number = 0) OR (?4 = 0 AND e.season_number > 0))
               AND (e.season_number < ?2 OR (e.season_number = ?2 AND e.episode_number < ?3))
               AND {EPISODE_PLAYABLE_FOR_E}
               AND (?5 IS NULL OR NOT EXISTS (
                   SELECT 1 FROM episode_files same_file
                   WHERE same_file.episode_id = e.id AND same_file.file_id = ?5
               ))
             ORDER BY e.season_number DESC, e.episode_number DESC LIMIT 1"
        );
        let previous = conn
            .query_row(
                &previous_sql,
                params![
                    current.show_id as i64,
                    current.season_number as i64,
                    current.episode_number as i64,
                    special as i64,
                    skip_file,
                ],
                |row| episode_from_row(row, 0),
            )
            .optional()?;
        let next_sql = format!(
            "SELECT {EPISODE_COLUMNS} FROM episodes e
             WHERE e.show_id = ?1
               AND ((?4 = 1 AND e.season_number = 0) OR (?4 = 0 AND e.season_number > 0))
               AND (e.season_number > ?2 OR (e.season_number = ?2 AND e.episode_number > ?3))
               AND {EPISODE_PLAYABLE_FOR_E}
               AND (?5 IS NULL OR NOT EXISTS (
                   SELECT 1 FROM episode_files same_file
                   WHERE same_file.episode_id = e.id AND same_file.file_id = ?5
               ))
             ORDER BY e.season_number ASC, e.episode_number ASC LIMIT 1"
        );
        let next = conn
            .query_row(
                &next_sql,
                params![
                    current.show_id as i64,
                    current.season_number as i64,
                    current.episode_number as i64,
                    special as i64,
                    skip_file,
                ],
                |row| episode_from_row(row, 0),
            )
            .optional()?;
        let previous_available = match &previous {
            Some(episode) => Some(episode_file_state(&conn, episode.id)?.1),
            None => None,
        };
        let next_available = match &next {
            Some(episode) => Some(episode_file_state(&conn, episode.id)?.1),
            None => None,
        };
        Ok(Some(AdjacentEpisodes {
            previous,
            next,
            previous_available,
            next_available,
        }))
    }
}
