use crate::images::load_art_refs;
use crate::media::{episode_from_row, load_movie, load_show, EPISODE_COLUMNS};
use crate::selection::{choose_file, effective_bit_rate, play_action_for, FileCandidate};
use crate::sources::load_file;
use crate::util::now_epoch_sec;
use crate::visibility::show_state_cte;
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use velox_model::library::{
    ContinueWatchingItem, Episode, ImageKind, ItemProgress, LibraryItem, MediaRef, MediaType,
    NextUp, PlayAction, PlayActionKind, IN_PROGRESS_MIN_POSITION_MS, WATCHED_PERCENT,
};

pub(crate) const RECENT_IDS_SQL: &str = "SELECT media_type, id FROM (
        SELECT 'movie' AS media_type, m.id AS id, m.added_at_epoch_sec AS added
        FROM movies m
        WHERE EXISTS (
            SELECT 1 FROM movie_files mf
            JOIN library_files lf ON lf.id = mf.file_id
            WHERE mf.movie_id = m.id
        )
        UNION ALL
        SELECT 'show' AS media_type, s.id AS id,
            s.latest_episode_added_at_epoch_sec AS added
        FROM shows s
        WHERE EXISTS (
            SELECT 1 FROM episodes e
            JOIN episode_files ef ON ef.episode_id = e.id
            JOIN library_files lf ON lf.id = ef.file_id
            WHERE e.show_id = s.id
        )
    )
    ORDER BY added DESC, id DESC
    LIMIT ?1";

pub(crate) fn long_unwatched_ids_sql() -> String {
    format!(
        "WITH {} {}",
        show_state_cte(None),
        r#"SELECT media_type, id FROM (
        SELECT 'movie' AS media_type, m.id AS id, m.added_at_epoch_sec AS added
        FROM movies m
        LEFT JOIN movie_play mp ON mp.movie_id = m.id
        WHERE COALESCE(mp.watched, 0) = 0
          AND mp.last_played_at_epoch_sec IS NULL
          AND m.added_at_epoch_sec <= ?1
          AND EXISTS (
              SELECT 1 FROM movie_files mf
              JOIN library_files lf ON lf.id = mf.file_id
              WHERE mf.movie_id = m.id
          )
          AND NOT EXISTS (
              SELECT 1 FROM movie_files mf
              JOIN play_states ps ON ps.file_id = mf.file_id
              WHERE mf.movie_id = m.id
          )
        UNION ALL
        SELECT 'show' AS media_type, s.id AS id, s.added_at_epoch_sec AS added
        FROM shows s
        LEFT JOIN show_state sp ON sp.show_id = s.id
        WHERE COALESCE(sp.watched, 0) = 0
          AND sp.last_played_at_epoch_sec IS NULL
          AND s.added_at_epoch_sec <= ?1
          AND EXISTS (
              SELECT 1 FROM episodes e
              JOIN episode_files ef ON ef.episode_id = e.id
              JOIN library_files lf ON lf.id = ef.file_id
              WHERE e.show_id = s.id
          )
          AND NOT EXISTS (
              SELECT 1 FROM episodes e
              JOIN episode_files ef ON ef.episode_id = e.id
              JOIN play_states ps ON ps.file_id = ef.file_id
              WHERE e.show_id = s.id
          )
    )
    ORDER BY added ASC, id ASC
    LIMIT ?2"#
    )
}

pub(crate) fn continue_movies_sql() -> String {
    format!(
        "SELECT mp.movie_id, mp.duration_ms,
                mp.last_played_at_epoch_sec, mp.updated_at_epoch_sec,
                mp.watched, mp.file_id, mp.position_ms
         FROM movie_play mp
         WHERE mp.position_ms >= {IN_PROGRESS_MIN_POSITION_MS}
           AND (mp.duration_ms = 0
                OR mp.position_ms * 100 < mp.duration_ms * {WATCHED_PERCENT})
           AND EXISTS (
               SELECT 1 FROM movie_files mf
               JOIN library_files lf ON lf.id = mf.file_id
               WHERE mf.movie_id = mp.movie_id
           )
         ORDER BY mp.last_played_at_epoch_sec IS NULL ASC,
                  mp.last_played_at_epoch_sec DESC,
                  mp.updated_at_epoch_sec DESC,
                  mp.movie_id ASC
         LIMIT ?1"
    )
}

pub(crate) fn continue_files_sql() -> String {
    format!(
        "SELECT ps.file_id, ps.position_ms, ps.duration_ms,
                ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec, s.available,
                ps.watched
         FROM play_states ps
         CROSS JOIN present_files lf ON lf.id = ps.file_id
         CROSS JOIN sources s ON s.id = lf.source_id
         WHERE ps.position_ms >= {IN_PROGRESS_MIN_POSITION_MS}
           AND (ps.duration_ms = 0
                OR ps.position_ms * 100 < ps.duration_ms * {WATCHED_PERCENT})
           AND (lf.in_library = 0
                OR (NOT EXISTS (
                        SELECT 1 FROM movie_files mf WHERE mf.file_id = lf.id
                    )
                    AND NOT EXISTS (
                        SELECT 1 FROM episode_files ef WHERE ef.file_id = lf.id
                    )))
         ORDER BY ps.last_played_at_epoch_sec DESC,
                  ps.updated_at_epoch_sec DESC,
                  ps.file_id ASC
         LIMIT ?1"
    )
}

#[cfg(test)]
pub(crate) fn show_episodes_sql() -> String {
    show_episodes_sql_for(1)
}

#[cfg(test)]
pub(crate) fn show_episodes_sql_for(count: usize) -> String {
    let placeholders = if count == 0 {
        "NULL".to_string()
    } else {
        (1..=count)
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "SELECT {EPISODE_COLUMNS},
                ep.file_id, ep.position_ms, ep.duration_ms, ep.watched,
                ep.last_played_at_epoch_sec, ep.updated_at_epoch_sec
         FROM episodes e
         LEFT JOIN episode_play ep ON ep.episode_id = e.id
         WHERE e.show_id IN ({placeholders})
         ORDER BY e.show_id ASC, e.season_number ASC, e.episode_number ASC"
    )
}

fn show_episode_files_sql(count: usize) -> String {
    let placeholders = if count == 0 {
        "NULL".to_string()
    } else {
        (1..=count)
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "SELECT e.show_id, e.id, lf.id, lf.width, lf.height, lf.hdr_format,
                lf.bit_rate_bps, lf.size_bytes, lf.duration_ms, s.available,
                ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
         FROM episodes e
         CROSS JOIN episode_files ef ON ef.episode_id = e.id
         CROSS JOIN library_files lf ON lf.id = ef.file_id
         CROSS JOIN sources s ON s.id = lf.source_id
         LEFT JOIN play_states ps ON ps.file_id = lf.id
         WHERE e.show_id IN ({placeholders})
         ORDER BY e.show_id ASC, e.id ASC, lf.id ASC"
    )
}

struct EpisodeRow {
    episode: Episode,
    has_library: bool,
    files: Vec<FileCandidate>,
    progress: Option<ItemProgress>,
    progress_updated_at: Option<i64>,
}

#[allow(clippy::large_enum_variant)]
enum PendingEntry {
    Ready(Box<ContinueWatchingItem>),
    Show {
        show_id: u64,
        episode: Episode,
        file_id: u64,
        position_ms: u64,
        duration_ms: u64,
        available: bool,
        action: PlayAction,
        last_activity_at_epoch_sec: i64,
        /// Season and number of the episode finished just before this one.
        previous: Option<(u32, u32)>,
    },
}

impl PendingEntry {
    fn last_activity(&self) -> i64 {
        match self {
            PendingEntry::Ready(item) => item.last_activity_at_epoch_sec,
            PendingEntry::Show {
                last_activity_at_epoch_sec,
                ..
            } => *last_activity_at_epoch_sec,
        }
    }

    fn tie_id(&self) -> u64 {
        match self {
            PendingEntry::Ready(item) => item
                .episode
                .as_ref()
                .map(|e| e.id)
                .or_else(|| item.movie.as_ref().map(|m| m.id))
                .or_else(|| item.file.as_ref().map(|f| f.id))
                .unwrap_or(item.file_id),
            PendingEntry::Show { episode, .. } => episode.id,
        }
    }
}

fn episode_is_watched(row: &EpisodeRow) -> bool {
    row.progress.as_ref().is_some_and(|value| value.watched)
}

fn eligible_action(progress: &ItemProgress) -> bool {
    progress.last_played_at_epoch_sec.is_some()
        && (progress.watched || progress.position_ms >= IN_PROGRESS_MIN_POSITION_MS)
}

fn find_real_start<F: Fn(u32) -> bool>(rows: &[EpisodeRow], in_group: F) -> Option<(usize, i64)> {
    struct Action {
        last_played: i64,
        updated: i64,
        file_id: u64,
        in_progress: bool,
        episodes: Vec<usize>,
    }
    let mut actions: HashMap<u64, Action> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        if !in_group(row.episode.season_number) {
            continue;
        }
        let Some(progress) = &row.progress else {
            continue;
        };
        if !eligible_action(progress) {
            continue;
        }
        let Some(last_played) = progress.last_played_at_epoch_sec else {
            continue;
        };
        let updated = row.progress_updated_at.unwrap_or(last_played);
        let in_progress = progress.in_progress();
        let entry = actions.entry(progress.file_id).or_insert(Action {
            last_played,
            updated,
            file_id: progress.file_id,
            in_progress,
            episodes: Vec::new(),
        });
        if (last_played, updated, progress.file_id)
            > (entry.last_played, entry.updated, entry.file_id)
        {
            entry.last_played = last_played;
            entry.updated = updated;
            entry.file_id = progress.file_id;
            entry.in_progress = in_progress;
        }
        entry.episodes.push(index);
    }
    let best = actions
        .into_values()
        .max_by_key(|action| (action.last_played, action.updated, action.file_id))?;
    let chosen = if best.in_progress {
        best.episodes.into_iter().min_by_key(|index| {
            let e = &rows[*index].episode;
            (e.season_number, e.episode_number)
        })?
    } else {
        best.episodes.into_iter().max_by_key(|index| {
            let e = &rows[*index].episode;
            (e.season_number, e.episode_number)
        })?
    };
    Some((chosen, best.last_played))
}

fn find_marked_start_with<F: Fn(u32) -> bool>(
    rows: &[EpisodeRow],
    in_group: F,
) -> Option<(usize, i64)> {
    let mut best: Option<(usize, (u32, u32))> = None;
    for (index, row) in rows.iter().enumerate() {
        if !in_group(row.episode.season_number) {
            continue;
        }
        let Some(progress) = &row.progress else {
            continue;
        };
        if progress.last_played_at_epoch_sec.is_some() || !progress.watched {
            continue;
        }
        let key = (row.episode.season_number, row.episode.episode_number);
        if best.is_none_or(|(_, existing)| key > existing) {
            best = Some((index, key));
        }
    }
    best.map(|(index, _)| {
        let time = rows[index]
            .progress_updated_at
            .or_else(|| {
                rows[index]
                    .progress
                    .as_ref()
                    .and_then(|p| p.last_played_at_epoch_sec)
            })
            .unwrap_or(0);
        (index, time)
    })
}

fn find_marked_start(rows: &[EpisodeRow]) -> Option<(usize, i64)> {
    find_marked_start_with(rows, |_| true)
}

fn candidate_from_start<F: Fn(u32) -> bool>(
    rows: &[EpisodeRow],
    start_index: usize,
    in_group: F,
) -> Option<usize> {
    let start = &rows[start_index];
    if let Some(progress) = &start.progress {
        if progress.in_progress() && start.has_library {
            return Some(start_index);
        }
    }
    let start_key = (start.episode.season_number, start.episode.episode_number);
    for (index, row) in rows.iter().enumerate() {
        let key = (row.episode.season_number, row.episode.episode_number);
        if key <= start_key || !in_group(row.episode.season_number) {
            continue;
        }
        if row.has_library && !episode_is_watched(row) {
            return Some(index);
        }
    }
    None
}

fn first_unwatched_regular(rows: &[EpisodeRow]) -> Option<usize> {
    rows.iter().position(|row| {
        row.episode.season_number != 0 && row.has_library && !episode_is_watched(row)
    })
}

fn first_with_library<F: Fn(u32) -> bool>(rows: &[EpisodeRow], in_group: F) -> Option<usize> {
    rows.iter()
        .position(|row| in_group(row.episode.season_number) && row.has_library)
}

fn first_regular_with_library(rows: &[EpisodeRow]) -> Option<usize> {
    first_with_library(rows, |season| season != 0)
        .or_else(|| first_with_library(rows, |season| season == 0))
}

fn next_library_after<F: Fn(u32) -> bool>(
    rows: &[EpisodeRow],
    start_index: usize,
    in_group: F,
) -> Option<usize> {
    let start_key = (
        rows.get(start_index)?.episode.season_number,
        rows.get(start_index)?.episode.episode_number,
    );
    rows.iter().enumerate().find_map(|(index, row)| {
        let key = (row.episode.season_number, row.episode.episode_number);
        (key > start_key && in_group(row.episode.season_number) && row.has_library).then_some(index)
    })
}

/// Resolution of what to play next for a show, shared by show details and
/// continue watching.
#[derive(Debug, Clone)]
pub(crate) struct ShowResolution {
    pub episode: Episode,
    pub file_id: u64,
    pub duration_ms: u64,
    pub available: bool,
    pub last_activity_at_epoch_sec: i64,
    pub started: bool,
    pub action: PlayAction,
}

fn resolution_from_row(
    conn: &Connection,
    rows: &[EpisodeRow],
    index: usize,
    last_activity: i64,
    started: bool,
) -> Result<Option<ShowResolution>, StorageError> {
    let Some(row) = rows.get(index) else {
        return Ok(None);
    };
    let Some(chosen) = choose_file(&row.files) else {
        return Ok(None);
    };
    let watched = row
        .progress
        .as_ref()
        .is_some_and(|progress| progress.watched);
    let action = match &row.progress {
        None => PlayAction {
            kind: if watched {
                PlayActionKind::Replay
            } else {
                PlayActionKind::Play
            },
            file_id: chosen.file_id,
            start_ms: 0,
            available: chosen.available,
        },
        Some(progress) if progress.file_id == chosen.file_id => {
            let (kind, start_ms) = if progress.in_progress() {
                (PlayActionKind::Resume, progress.position_ms)
            } else if watched {
                (PlayActionKind::Replay, 0)
            } else {
                (PlayActionKind::Play, 0)
            };
            PlayAction {
                kind,
                file_id: chosen.file_id,
                start_ms,
                available: chosen.available,
            }
        }
        Some(_) => play_action_for(conn, chosen.file_id, chosen.available, watched)?,
    };
    let duration_ms = chosen
        .duration_ms
        .filter(|value| *value > 0)
        .or_else(|| {
            row.progress
                .as_ref()
                .map(|progress| progress.duration_ms)
                .filter(|value| *value > 0)
        })
        .unwrap_or_else(|| row.episode.runtime_ms.unwrap_or(0));
    Ok(Some(ShowResolution {
        episode: row.episode.clone(),
        file_id: action.file_id,
        duration_ms,
        available: action.available,
        last_activity_at_epoch_sec: last_activity,
        started,
        action,
    }))
}

fn resolve_show_next_up(
    conn: &Connection,
    rows: &[EpisodeRow],
) -> Result<Option<ShowResolution>, StorageError> {
    let Some((start_index, sort_time)) =
        find_real_start(rows, |_| true).or_else(|| find_marked_start(rows))
    else {
        let Some(index) = first_regular_with_library(rows) else {
            return Ok(None);
        };
        return resolution_from_row(conn, rows, index, 0, false);
    };
    let start_season = rows[start_index].episode.season_number;
    let mut regular_start: Option<usize> = (start_season != 0).then_some(start_index);
    let mut candidate: Option<usize>;
    if start_season == 0 {
        candidate = candidate_from_start(rows, start_index, |season| season == 0);
        if candidate.is_none() {
            let regular = find_real_start(rows, |season| season != 0)
                .or_else(|| find_marked_start_with(rows, |season| season != 0));
            if let Some((index, _)) = regular {
                regular_start = Some(index);
                candidate = candidate_from_start(rows, index, |season| season != 0);
            }
            if candidate.is_none() {
                candidate = first_unwatched_regular(rows);
            }
        }
    } else {
        candidate = candidate_from_start(rows, start_index, |season| season != 0);
    }
    if let Some(index) = candidate {
        return resolution_from_row(conn, rows, index, sort_time, true);
    }
    if let Some(index) = first_unwatched_regular(rows) {
        return resolution_from_row(conn, rows, index, sort_time, true);
    }
    // Every episode in the walk is watched. Replaying moves to the episode
    // after the most recently played regular episode when it is not the last,
    // otherwise it wraps to the first.
    if let Some(first_regular) = first_with_library(rows, |season| season != 0) {
        let group_start = regular_start
            .or_else(|| find_real_start(rows, |season| season != 0).map(|(index, _)| index))
            .or_else(|| find_marked_start_with(rows, |season| season != 0).map(|(index, _)| index));
        let index = group_start
            .and_then(|index| next_library_after(rows, index, |season| season != 0))
            .unwrap_or(first_regular);
        return resolution_from_row(conn, rows, index, sort_time, true);
    }
    if start_season == 0 {
        let index = next_library_after(rows, start_index, |season| season == 0)
            .or_else(|| first_with_library(rows, |season| season == 0));
        if let Some(index) = index {
            return resolution_from_row(conn, rows, index, sort_time, true);
        }
    }
    Ok(None)
}

pub(crate) fn load_show_resolution(
    conn: &Connection,
    show_id: u64,
) -> Result<Option<ShowResolution>, StorageError> {
    let mut progress_map: HashMap<(u64, u64), (ItemProgress, Option<i64>)> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT ep.episode_id, ep.file_id, ep.position_ms, ep.duration_ms,
                    ep.watched, ep.last_played_at_epoch_sec, ep.updated_at_epoch_sec
             FROM episode_play ep
             JOIN episodes e ON e.id = ep.episode_id
             WHERE e.show_id = ?1",
        )?;
        let rows = stmt.query_map(params![show_id as i64], |row| {
            let episode_id: i64 = row.get(0)?;
            Ok((
                episode_id as u64,
                ItemProgress {
                    file_id: row.get::<_, i64>(1)? as u64,
                    position_ms: row.get::<_, i64>(2)?.max(0) as u64,
                    duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                    watched: row.get::<_, i64>(4)? != 0,
                    last_played_at_epoch_sec: row.get(5)?,
                },
                row.get::<_, Option<i64>>(6)?,
            ))
        })?;
        for row in rows {
            let (episode_id, progress, updated) = row?;
            progress_map.insert((show_id, episode_id), (progress, updated));
        }
    }
    let mut rows_by_show = load_episode_rows_for_shows(conn, &[show_id], &progress_map)?;
    let Some(rows) = rows_by_show.remove(&show_id) else {
        return Ok(None);
    };
    resolve_show_next_up(conn, &rows)
}

/// The next episode of each show, read with one pass over playback state.
pub(crate) fn load_show_next_ups(
    conn: &Connection,
    show_ids: &[u64],
) -> Result<HashMap<u64, NextUp>, StorageError> {
    if show_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let list = show_ids
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let mut progress_map: HashMap<(u64, u64), (ItemProgress, Option<i64>)> = HashMap::new();
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT ep.episode_id, ep.file_id, ep.position_ms, ep.duration_ms,
                    ep.watched, ep.last_played_at_epoch_sec, ep.updated_at_epoch_sec,
                    e.show_id
             FROM episode_play ep
             JOIN episodes e ON e.id = ep.episode_id
             WHERE e.show_id IN ({list})"
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok((
                (row.get::<_, i64>(7)? as u64, row.get::<_, i64>(0)? as u64),
                ItemProgress {
                    file_id: row.get::<_, i64>(1)? as u64,
                    position_ms: row.get::<_, i64>(2)?.max(0) as u64,
                    duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                    watched: row.get::<_, i64>(4)? != 0,
                    last_played_at_epoch_sec: row.get(5)?,
                },
                row.get::<_, Option<i64>>(6)?,
            ))
        })?;
        for row in rows {
            let (key, progress, updated) = row?;
            progress_map.insert(key, (progress, updated));
        }
    }
    let mut result = HashMap::new();
    for (show_id, rows) in load_episode_rows_for_shows(conn, show_ids, &progress_map)? {
        if let Some(resolution) = resolve_show_next_up(conn, &rows)? {
            result.insert(show_id, next_up_from_resolution(&resolution));
        }
    }
    Ok(result)
}

fn next_up_from_resolution(resolution: &ShowResolution) -> NextUp {
    NextUp {
        season_id: resolution.episode.season_id,
        episode_id: resolution.episode.id,
        season_number: resolution.episode.season_number,
        episode_number: resolution.episode.episode_number,
        action: resolution.action.clone(),
    }
}

fn load_episode_rows_for_shows(
    conn: &Connection,
    show_ids: &[u64],
    progress_map: &HashMap<(u64, u64), (ItemProgress, Option<i64>)>,
) -> Result<HashMap<u64, Vec<EpisodeRow>>, StorageError> {
    if show_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = (1..=show_ids.len())
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let values: Vec<rusqlite::types::Value> = show_ids
        .iter()
        .map(|id| rusqlite::types::Value::Integer(*id as i64))
        .collect();
    let sql = format!(
        "SELECT {EPISODE_COLUMNS} FROM episodes
         WHERE show_id IN ({placeholders})
         ORDER BY show_id ASC, season_number ASC, episode_number ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |row| {
        episode_from_row(row, 0)
    })?;
    let mut result: HashMap<u64, Vec<EpisodeRow>> = HashMap::new();
    for row in rows {
        let episode = row?;
        let progress = progress_map.get(&(episode.show_id, episode.id));
        result.entry(episode.show_id).or_default().push(EpisodeRow {
            episode,
            has_library: false,
            files: Vec::new(),
            progress: progress.map(|(p, _)| p.clone()),
            progress_updated_at: progress.and_then(|(_, u)| *u),
        });
    }
    let files_sql = show_episode_files_sql(show_ids.len());
    let mut file_stmt = conn.prepare(&files_sql)?;
    let file_rows = file_stmt.query_map(rusqlite::params_from_iter(values.iter()), |row| {
        let width = row.get::<_, Option<i64>>(3)?.map(|v| v.max(0) as u32);
        let height = row.get::<_, Option<i64>>(4)?.map(|v| v.max(0) as u32);
        let hdr_raw: Option<String> = row.get(5)?;
        let hdr_format = hdr_raw.as_deref().and_then(crate::util::hdr_from_str);
        let probed = row
            .get::<_, Option<i64>>(6)?
            .filter(|v| *v > 0)
            .map(|v| v as u64);
        let size_bytes = row.get::<_, i64>(7)?.max(0) as u64;
        let duration_ms = row
            .get::<_, Option<i64>>(8)?
            .filter(|v| *v > 0)
            .map(|v| v as u64);
        let available = row.get::<_, i64>(9)? != 0;
        let last_played = row.get::<_, Option<i64>>(10)?;
        let updated = row.get::<_, Option<i64>>(11)?.unwrap_or(0);
        let file_id = row.get::<_, i64>(2)? as u64;
        Ok((
            row.get::<_, i64>(0)? as u64,
            row.get::<_, i64>(1)? as u64,
            FileCandidate {
                file_id,
                available,
                resolution: velox_model::library::resolution_bucket(width, height),
                hdr_format,
                bit_rate_bps: effective_bit_rate(size_bytes, duration_ms, probed),
                last_played_at: last_played,
                updated_at: updated,
                duration_ms,
            },
        ))
    })?;
    for row in file_rows {
        let (show_id, episode_id, candidate) = row?;
        if let Some(list) = result.get_mut(&show_id) {
            if let Some(entry) = list.iter_mut().find(|entry| entry.episode.id == episode_id) {
                entry.has_library = true;
                entry.files.push(candidate);
            }
        }
    }
    Ok(result)
}

struct CompactProgressRow {
    episode_id: u64,
    season_number: u32,
    episode_number: u32,
    progress: ItemProgress,
    updated_at: Option<i64>,
}

struct CompactShowProgress {
    starts: Vec<(u64, i64)>,
    progress: HashMap<(u64, u64), (ItemProgress, Option<i64>)>,
}

fn load_compact_show_progress(conn: &Connection) -> Result<CompactShowProgress, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT e.show_id, e.id, e.season_number, e.episode_number,
                ep.file_id, ep.position_ms, ep.duration_ms, ep.watched,
                ep.last_played_at_epoch_sec, ep.updated_at_epoch_sec
         FROM episode_play ep
         JOIN episodes e ON e.id = ep.episode_id
         ORDER BY e.show_id ASC, e.season_number ASC, e.episode_number ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)? as u64,
            CompactProgressRow {
                episode_id: row.get::<_, i64>(1)? as u64,
                season_number: row.get::<_, i64>(2)?.max(0) as u32,
                episode_number: row.get::<_, i64>(3)?.max(0) as u32,
                progress: ItemProgress {
                    file_id: row.get::<_, i64>(4)? as u64,
                    position_ms: row.get::<_, i64>(5)?.max(0) as u64,
                    duration_ms: row.get::<_, i64>(6)?.max(0) as u64,
                    watched: row.get::<_, i64>(7)? != 0,
                    last_played_at_epoch_sec: row.get(8)?,
                },
                updated_at: row.get(9)?,
            },
        ))
    })?;
    let mut by_show: HashMap<u64, Vec<CompactProgressRow>> = HashMap::new();
    let mut progress_map: HashMap<(u64, u64), (ItemProgress, Option<i64>)> = HashMap::new();
    for row in rows {
        let (show_id, compact) = row?;
        progress_map.insert(
            (show_id, compact.episode_id),
            (compact.progress.clone(), compact.updated_at),
        );
        by_show.entry(show_id).or_default().push(compact);
    }
    let mut starts = Vec::new();
    for (show_id, rows) in by_show {
        if let Some((_, time)) = compact_show_start(&rows) {
            starts.push((show_id, time));
        }
    }
    starts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(CompactShowProgress {
        starts,
        progress: progress_map,
    })
}

fn compact_show_start(rows: &[CompactProgressRow]) -> Option<(usize, i64)> {
    struct Action {
        last_played: i64,
        updated: i64,
        file_id: u64,
        in_progress: bool,
        rows: Vec<usize>,
    }
    let mut actions: HashMap<u64, Action> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let Some(last_played) = row.progress.last_played_at_epoch_sec else {
            continue;
        };
        if !(row.progress.watched || row.progress.position_ms >= IN_PROGRESS_MIN_POSITION_MS) {
            continue;
        }
        let updated = row.updated_at.unwrap_or(last_played);
        let in_progress = row.progress.in_progress();
        let entry = actions.entry(row.progress.file_id).or_insert(Action {
            last_played,
            updated,
            file_id: row.progress.file_id,
            in_progress,
            rows: Vec::new(),
        });
        if (last_played, updated, row.progress.file_id)
            > (entry.last_played, entry.updated, entry.file_id)
        {
            entry.last_played = last_played;
            entry.updated = updated;
            entry.file_id = row.progress.file_id;
            entry.in_progress = in_progress;
        }
        entry.rows.push(index);
    }
    if let Some(best) = actions
        .into_values()
        .max_by_key(|action| (action.last_played, action.updated, action.file_id))
    {
        let chosen = if best.in_progress {
            best.rows.into_iter().min_by_key(|index| {
                let row = &rows[*index];
                (row.season_number, row.episode_number)
            })?
        } else {
            best.rows.into_iter().max_by_key(|index| {
                let row = &rows[*index];
                (row.season_number, row.episode_number)
            })?
        };
        return Some((chosen, best.last_played));
    }
    let mut marked: Option<(usize, (u32, u32))> = None;
    for (index, row) in rows.iter().enumerate() {
        if row.progress.last_played_at_epoch_sec.is_some() || !row.progress.watched {
            continue;
        }
        let key = (row.season_number, row.episode_number);
        if marked.is_none_or(|(_, existing)| key > existing) {
            marked = Some((index, key));
        }
    }
    marked.map(|(index, _)| {
        (
            index,
            rows[index]
                .updated_at
                .or(rows[index].progress.last_played_at_epoch_sec)
                .unwrap_or(0),
        )
    })
}

/// The finished episode that the walk to `next_id` started from.
fn finished_before(rows: &[EpisodeRow], next_id: u64) -> Option<(u32, u32)> {
    let (index, _) = find_real_start(rows, |_| true).or_else(|| find_marked_start(rows))?;
    let row = &rows[index];
    (row.episode.id != next_id && episode_is_watched(row))
        .then_some((row.episode.season_number, row.episode.episode_number))
}

fn compute_show_entry(
    conn: &Connection,
    rows: &[EpisodeRow],
    show_id: u64,
) -> Result<Option<PendingEntry>, StorageError> {
    let Some(resolution) = resolve_show_next_up(conn, rows)? else {
        return Ok(None);
    };
    if !resolution.started || resolution.action.kind == PlayActionKind::Replay {
        return Ok(None);
    }
    let previous = if resolution.action.kind == PlayActionKind::Play {
        finished_before(rows, resolution.episode.id)
    } else {
        None
    };
    Ok(Some(PendingEntry::Show {
        previous,
        show_id,
        episode: resolution.episode,
        file_id: resolution.file_id,
        position_ms: resolution.action.start_ms,
        duration_ms: resolution.duration_ms,
        available: resolution.available,
        action: resolution.action,
        last_activity_at_epoch_sec: resolution.last_activity_at_epoch_sec,
    }))
}

pub(crate) fn show_next_up(
    conn: &Connection,
    show_id: u64,
) -> Result<Option<NextUp>, StorageError> {
    Ok(load_show_resolution(conn, show_id)?.map(|resolution| next_up_from_resolution(&resolution)))
}

fn load_ids(
    conn: &Connection,
    sql: &str,
    params: &[rusqlite::types::Value],
) -> Result<Vec<LibraryItem>, StorageError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
        let media_type: String = row.get(0)?;
        let id: i64 = row.get(1)?;
        let media_type = match media_type.as_str() {
            "movie" => MediaType::Movie,
            "show" => MediaType::Show,
            _ => MediaType::Movie,
        };
        Ok((media_type, id as u64))
    })?;
    let mut keys = Vec::new();
    for row in rows {
        keys.push(row?);
    }
    crate::library::load_library_items_by_ids(conn, &keys)
}

/// Names the device each item was last played on, when it was not this one.
/// The state may be that of another version of the title.
fn fill_played_on(
    conn: &rusqlite::Connection,
    items: &mut [ContinueWatchingItem],
) -> Result<(), StorageError> {
    let ids: Vec<u64> = items.iter().map(|item| item.file_id).collect();
    let ids = serde_json::to_string(&ids).map_err(|e| StorageError::InvalidData(e.to_string()))?;
    let mut statement = conn.prepare_cached(
        "WITH item (id) AS (
             SELECT value FROM json_each(?1) WHERE EXISTS (SELECT 1 FROM sync_devices)
         ), version (item_id, file_id) AS (
             SELECT id, id FROM item
             UNION
             SELECT i.id, other.file_id FROM item i
             JOIN movie_files mf ON mf.file_id = i.id
             JOIN movie_files other ON other.movie_id = mf.movie_id
                  AND COALESCE(other.part, 0) = COALESCE(mf.part, 0)
             UNION
             SELECT i.id, other.file_id FROM item i
             JOIN episode_files ef ON ef.file_id = i.id
             JOIN episode_files other ON other.episode_id = ef.episode_id
         ), latest AS (
             SELECT v.item_id, ps.from_device,
                    ROW_NUMBER() OVER (
                        PARTITION BY v.item_id
                        ORDER BY ps.last_played_at_epoch_sec DESC, ps.changed_ms DESC) AS n
             FROM version v JOIN play_states ps ON ps.file_id = v.file_id
         )
         SELECT l.item_id, d.name, d.model FROM latest l
         JOIN sync_devices d ON d.device_id = l.from_device
         WHERE l.n = 1",
    )?;
    let rows = statement.query_map([ids], |row| {
        Ok((
            row.get::<_, i64>(0)? as u64,
            crate::progress::played_on(row, 1)?,
        ))
    })?;
    for row in rows {
        let (file_id, device) = row?;
        for item in items.iter_mut().filter(|item| item.file_id == file_id) {
            item.from_device.clone_from(&device);
        }
    }
    Ok(())
}

impl VeloxDatabase {
    /// Returns continue-watching entries ordered by most recent activity.
    ///
    /// Movies and standalone files need at least one minute of progress and
    /// are included regardless of an earlier watched flag. Shows produce at
    /// most one entry based on the most recently played episode (by
    /// last-played time), walking only within regular seasons or specials.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_continue_watching(
        &self,
        limit: usize,
    ) -> Result<Vec<ContinueWatchingItem>, StorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn()?;
        let mut entries: Vec<PendingEntry> = Vec::new();

        {
            let sql = continue_movies_sql();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![limit as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, i64>(1)?.max(0) as u64,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)? != 0,
                    row.get::<_, i64>(5)? as u64,
                    row.get::<_, i64>(6)?.max(0) as u64,
                ))
            })?;
            let mut movie_rows = Vec::new();
            for row in rows {
                movie_rows.push(row?);
            }
            for (
                movie_id,
                fallback_duration_ms,
                last_played,
                updated,
                watched,
                progress_file_id,
                progress_position_ms,
            ) in movie_rows
            {
                if let Some(movie) = load_movie(&conn, movie_id)? {
                    let activity = last_played.unwrap_or(updated);
                    let candidates = self.load_movie_file_candidates(&conn, movie_id)?;
                    let Some(chosen) = choose_file(&candidates) else {
                        continue;
                    };
                    let action = if progress_file_id == chosen.file_id {
                        let (kind, start_ms) = if velox_model::library::is_in_progress(
                            progress_position_ms,
                            fallback_duration_ms,
                        ) {
                            (PlayActionKind::Resume, progress_position_ms)
                        } else if watched {
                            (PlayActionKind::Replay, 0)
                        } else {
                            (PlayActionKind::Play, 0)
                        };
                        PlayAction {
                            kind,
                            file_id: chosen.file_id,
                            start_ms,
                            available: chosen.available,
                        }
                    } else {
                        play_action_for(&conn, chosen.file_id, chosen.available, watched)?
                    };
                    if action.kind != PlayActionKind::Resume {
                        continue;
                    }
                    let duration_ms = chosen
                        .duration_ms
                        .filter(|value| *value > 0)
                        .unwrap_or(fallback_duration_ms);
                    entries.push(PendingEntry::Ready(Box::new(ContinueWatchingItem {
                        movie: Some(movie),
                        show: None,
                        episode: None,
                        file: None,
                        file_id: action.file_id,
                        available: action.available,
                        position_ms: action.start_ms,
                        duration_ms,
                        last_activity_at_epoch_sec: activity,
                        from_device: None,
                        poster: None,
                        backdrop: None,
                        logo: None,
                        still: None,
                        pause_frame: None,
                        action,
                        previous_season_number: None,
                        previous_episode_number: None,
                    })));
                }
            }
        }

        {
            let sql = continue_files_sql();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![limit as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, i64>(1)?.max(0) as u64,
                    row.get::<_, i64>(2)?.max(0) as u64,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)? != 0,
                    row.get::<_, i64>(6)? != 0,
                ))
            })?;
            let mut file_rows = Vec::new();
            for row in rows {
                file_rows.push(row?);
            }
            for (
                file_id,
                position_ms,
                duration_ms,
                last_played,
                updated,
                available,
                watched_flag,
            ) in file_rows
            {
                if let Some(file) = load_file(&conn, file_id)? {
                    let activity = last_played.unwrap_or(updated);
                    let watched = watched_flag
                        || (duration_ms > 0
                            && position_ms.saturating_mul(100)
                                >= duration_ms.saturating_mul(WATCHED_PERCENT));
                    let action = play_action_for(&conn, file_id, available, watched)?;
                    if action.kind != PlayActionKind::Resume {
                        continue;
                    }
                    entries.push(PendingEntry::Ready(Box::new(ContinueWatchingItem {
                        movie: None,
                        show: None,
                        episode: None,
                        file: Some(file),
                        file_id: action.file_id,
                        available: action.available,
                        position_ms: action.start_ms,
                        duration_ms,
                        last_activity_at_epoch_sec: activity,
                        from_device: None,
                        poster: None,
                        backdrop: None,
                        logo: None,
                        still: None,
                        pause_frame: None,
                        action,
                        previous_season_number: None,
                        previous_episode_number: None,
                    })));
                }
            }
        }
        {
            let CompactShowProgress {
                starts: show_starts,
                progress: progress_map,
            } = load_compact_show_progress(&conn)?;
            let mut index = 0usize;
            while index < show_starts.len() {
                if entries.len() >= limit {
                    let mut times: Vec<i64> =
                        entries.iter().map(|entry| entry.last_activity()).collect();
                    times.sort_unstable_by(|a, b| b.cmp(a));
                    let cutoff = times[limit - 1];
                    if show_starts[index].1 < cutoff {
                        break;
                    }
                }
                let batch_end = (index + limit.max(1)).min(show_starts.len());
                let batch_ids: Vec<u64> = show_starts[index..batch_end]
                    .iter()
                    .map(|(show_id, _)| *show_id)
                    .collect();
                let mut rows_by_show =
                    load_episode_rows_for_shows(&conn, &batch_ids, &progress_map)?;
                for (show_id, _) in &show_starts[index..batch_end] {
                    if let Some(episode_rows) = rows_by_show.remove(show_id) {
                        if let Some(entry) = compute_show_entry(&conn, &episode_rows, *show_id)? {
                            entries.push(entry);
                        }
                    }
                }
                index = batch_end;
            }
        }
        entries.sort_by(|a, b| {
            b.last_activity()
                .cmp(&a.last_activity())
                .then_with(|| a.tie_id().cmp(&b.tie_id()))
        });
        let mut items = Vec::new();
        for entry in entries.into_iter().take(limit) {
            match entry {
                PendingEntry::Ready(item) => items.push(*item),
                PendingEntry::Show {
                    show_id,
                    episode,
                    file_id,
                    position_ms,
                    duration_ms,
                    available,
                    action,
                    last_activity_at_epoch_sec,
                    previous,
                } => {
                    if let Some(show) = load_show(&conn, show_id)? {
                        items.push(ContinueWatchingItem {
                            movie: None,
                            show: Some(show),
                            episode: Some(episode),
                            file: None,
                            file_id,
                            available,
                            position_ms,
                            duration_ms,
                            last_activity_at_epoch_sec,
                            from_device: None,
                            poster: None,
                            backdrop: None,
                            logo: None,
                            still: None,
                            pause_frame: None,
                            action,
                            previous_season_number: previous.map(|(season, _)| season),
                            previous_episode_number: previous.map(|(_, number)| number),
                        });
                    }
                }
            }
        }
        let mut targets: Vec<(MediaRef, ImageKind)> = Vec::new();
        for item in &items {
            if let Some(movie) = &item.movie {
                targets.push((MediaRef::Movie(movie.id), ImageKind::Poster));
                targets.push((MediaRef::Movie(movie.id), ImageKind::Backdrop));
                targets.push((MediaRef::Movie(movie.id), ImageKind::Logo));
            }
            if let Some(show) = &item.show {
                targets.push((MediaRef::Show(show.id), ImageKind::Poster));
                targets.push((MediaRef::Show(show.id), ImageKind::Backdrop));
                targets.push((MediaRef::Show(show.id), ImageKind::Logo));
            }
            if let Some(episode) = &item.episode {
                targets.push((MediaRef::Episode(episode.id), ImageKind::Still));
            }
            targets.push((MediaRef::File(item.file_id), ImageKind::PauseFrame));
        }
        let art = load_art_refs(&conn, &targets)?;
        for item in &mut items {
            if let Some(movie) = &item.movie {
                item.poster = art
                    .get(&(MediaRef::Movie(movie.id), ImageKind::Poster))
                    .cloned();
                item.backdrop = art
                    .get(&(MediaRef::Movie(movie.id), ImageKind::Backdrop))
                    .cloned();
                item.logo = art
                    .get(&(MediaRef::Movie(movie.id), ImageKind::Logo))
                    .cloned();
            }
            if let Some(show) = &item.show {
                item.poster = art
                    .get(&(MediaRef::Show(show.id), ImageKind::Poster))
                    .cloned();
                item.backdrop = art
                    .get(&(MediaRef::Show(show.id), ImageKind::Backdrop))
                    .cloned();
                item.logo = art
                    .get(&(MediaRef::Show(show.id), ImageKind::Logo))
                    .cloned();
            }
            if let Some(episode) = &item.episode {
                item.still = art
                    .get(&(MediaRef::Episode(episode.id), ImageKind::Still))
                    .cloned();
            }
            item.pause_frame = art
                .get(&(MediaRef::File(item.file_id), ImageKind::PauseFrame))
                .cloned();
        }
        fill_played_on(&conn, &mut items)?;
        Ok(items)
    }

    /// Returns recently added movies and shows.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_recently_added(&self, limit: usize) -> Result<Vec<LibraryItem>, StorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn()?;
        load_ids(
            &conn,
            RECENT_IDS_SQL,
            &[rusqlite::types::Value::Integer(limit as i64)],
        )
    }

    /// Returns items added more than `days` days ago that have never been opened.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_long_unwatched(
        &self,
        days: u32,
        limit: usize,
    ) -> Result<Vec<LibraryItem>, StorageError> {
        self.get_long_unwatched_at(days, now_epoch_sec(), limit)
    }

    /// Same as [`Self::get_long_unwatched`] with an explicit current time for
    /// deterministic callers and tests.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_long_unwatched_at(
        &self,
        days: u32,
        now_epoch_sec: i64,
        limit: usize,
    ) -> Result<Vec<LibraryItem>, StorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn()?;
        let threshold = now_epoch_sec.saturating_sub((days as i64).saturating_mul(86_400));
        let sql = long_unwatched_ids_sql();
        load_ids(
            &conn,
            &sql,
            &[
                rusqlite::types::Value::Integer(threshold),
                rusqlite::types::Value::Integer(limit as i64),
            ],
        )
    }
}
