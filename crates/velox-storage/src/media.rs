use crate::home::show_next_up;
use crate::images::{load_art_refs, replace_images_on};
use crate::links::{apply_links_batch_in_tx, apply_links_in_tx, ensure_episode_placeholders};
use crate::progress::{load_movie_progress, load_show_episode_progress, resume_position_on};
use crate::selection::{choose_file, effective_bit_rate, play_action_for, FileCandidate};
use crate::sort::sort_fields;
use crate::sources::{file_from_row, FILE_COLUMNS, FILE_COLUMN_COUNT};
use crate::tracks::load_tracks_for_files;
use crate::util::{
    bump_revision, file_name_of_locator, folder_of_locator, invalid_column, match_status_from_str,
    match_status_str, normalize_search, now_epoch_sec, sort_title_or, title_search_text,
};
use crate::visibility::{EPISODE_VISIBLE_E, MOVIE_VISIBLE_M, SHOW_VISIBLE_S};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};
use velox_model::library::{
    resolution_bucket, AdjacentEpisodes, Credit, CreditInput, Episode, EpisodeScrape,
    EpisodeWithProgress, FileDetail, FileTarget, ImageKind, MatchOrigin, MatchOutcome, MatchStatus,
    MediaRef, Movie, MovieDetail, MovieScrape, MovieVersion, Person, PersonInput, Season,
    SeasonDetail, SeasonScrape, Show, ShowDetail, ShowFile, ShowScrape, UnmatchedItems,
};

pub(crate) const MOVIE_COLUMNS: &str = "id, title, original_title, sort_title, year, overview, \
    runtime_ms, rating, tmdb_id, imdb_id, match_status, added_at_epoch_sec";
pub(crate) const SHOW_COLUMNS: &str = "id, title, original_title, sort_title, year, overview, \
    rating, tmdb_id, imdb_id, match_status, added_at_epoch_sec";
pub(crate) const SEASON_COLUMNS: &str = "id, show_id, season_number, title, overview";
pub(crate) const EPISODE_COLUMNS: &str = "id, show_id, season_id, season_number, episode_number, \
    title, original_title, overview, runtime_ms, rating, tmdb_id, match_status, added_at_epoch_sec";

pub(crate) const EPISODE_PLAYABLE_FOR_E: &str = "EXISTS (
    SELECT 1 FROM episode_files ef
    JOIN library_files lf ON lf.id = ef.file_id
    WHERE ef.episode_id = e.id
)";

pub(crate) fn episode_file_state(
    conn: &Connection,
    episode_id: u64,
) -> Result<(bool, bool), StorageError> {
    let (has_file, available): (i64, i64) = conn.query_row(
        "SELECT
            EXISTS (
                SELECT 1 FROM episode_files ef
                JOIN library_files lf ON lf.id = ef.file_id
                WHERE ef.episode_id = ?1
            ),
            EXISTS (
                SELECT 1 FROM episode_files ef
                JOIN library_files lf ON lf.id = ef.file_id
                JOIN sources s ON s.id = lf.source_id
                WHERE ef.episode_id = ?1
                  AND s.available != 0
            )",
        params![episode_id as i64],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok((has_file != 0, available != 0))
}

pub(crate) fn movie_from_row(row: &Row<'_>, offset: usize) -> rusqlite::Result<Movie> {
    let id: i64 = row.get(offset)?;
    let year: Option<i64> = row.get(offset + 4)?;
    let runtime: Option<i64> = row.get(offset + 6)?;
    let tmdb: Option<i64> = row.get(offset + 8)?;
    let status_raw: String = row.get(offset + 10)?;
    let status = match_status_from_str(&status_raw)
        .ok_or_else(|| invalid_column(offset + 10, format!("unknown match status {status_raw}")))?;
    Ok(Movie {
        id: id as u64,
        title: row.get(offset + 1)?,
        original_title: row.get(offset + 2)?,
        sort_title: row.get(offset + 3)?,
        year: year.map(|v| v.max(0) as u16),
        overview: row.get(offset + 5)?,
        runtime_ms: runtime.map(|v| v.max(0) as u64),
        rating: row.get(offset + 7)?,
        genres: Vec::new(),
        tmdb_id: tmdb.map(|v| v.max(0) as u64),
        imdb_id: row.get(offset + 9)?,
        match_status: status,
        added_at_epoch_sec: row.get(offset + 11)?,
    })
}

pub(crate) fn show_from_row(row: &Row<'_>, offset: usize) -> rusqlite::Result<Show> {
    let id: i64 = row.get(offset)?;
    let year: Option<i64> = row.get(offset + 4)?;
    let tmdb: Option<i64> = row.get(offset + 7)?;
    let status_raw: String = row.get(offset + 9)?;
    let status = match_status_from_str(&status_raw)
        .ok_or_else(|| invalid_column(offset + 9, format!("unknown match status {status_raw}")))?;
    Ok(Show {
        id: id as u64,
        title: row.get(offset + 1)?,
        original_title: row.get(offset + 2)?,
        sort_title: row.get(offset + 3)?,
        year: year.map(|v| v.max(0) as u16),
        overview: row.get(offset + 5)?,
        rating: row.get(offset + 6)?,
        genres: Vec::new(),
        tmdb_id: tmdb.map(|v| v.max(0) as u64),
        imdb_id: row.get(offset + 8)?,
        match_status: status,
        added_at_epoch_sec: row.get(offset + 10)?,
    })
}

pub(crate) fn season_from_row(row: &Row<'_>, offset: usize) -> rusqlite::Result<Season> {
    let id: i64 = row.get(offset)?;
    let show_id: i64 = row.get(offset + 1)?;
    let number: i64 = row.get(offset + 2)?;
    Ok(Season {
        id: id as u64,
        show_id: show_id as u64,
        season_number: number.max(0) as u32,
        title: row.get(offset + 3)?,
        overview: row.get(offset + 4)?,
    })
}

pub(crate) fn episode_from_row(row: &Row<'_>, offset: usize) -> rusqlite::Result<Episode> {
    let id: i64 = row.get(offset)?;
    let show_id: i64 = row.get(offset + 1)?;
    let season_id: i64 = row.get(offset + 2)?;
    let season_number: i64 = row.get(offset + 3)?;
    let episode_number: i64 = row.get(offset + 4)?;
    let runtime: Option<i64> = row.get(offset + 8)?;
    let tmdb: Option<i64> = row.get(offset + 10)?;
    let status_raw: String = row.get(offset + 11)?;
    let status = match_status_from_str(&status_raw)
        .ok_or_else(|| invalid_column(offset + 11, format!("unknown match status {status_raw}")))?;
    Ok(Episode {
        id: id as u64,
        show_id: show_id as u64,
        season_id: season_id as u64,
        season_number: season_number.max(0) as u32,
        episode_number: episode_number.max(0) as u32,
        title: row.get(offset + 5)?,
        original_title: row.get(offset + 6)?,
        overview: row.get(offset + 7)?,
        runtime_ms: runtime.map(|v| v.max(0) as u64),
        rating: row.get(offset + 9)?,
        tmdb_id: tmdb.map(|v| v.max(0) as u64),
        match_status: status,
        added_at_epoch_sec: row.get(offset + 12)?,
    })
}

fn load_movie_genres(conn: &Connection, movie_id: u64) -> Result<Vec<String>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT genre FROM movie_genres WHERE movie_id = ?1 ORDER BY genre COLLATE NOCASE ASC",
    )?;
    let rows = stmt.query_map(params![movie_id as i64], |row| row.get(0))?;
    let mut genres = Vec::new();
    for row in rows {
        genres.push(row?);
    }
    Ok(genres)
}

fn load_show_genres(conn: &Connection, show_id: u64) -> Result<Vec<String>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT genre FROM show_genres WHERE show_id = ?1 ORDER BY genre COLLATE NOCASE ASC",
    )?;
    let rows = stmt.query_map(params![show_id as i64], |row| row.get(0))?;
    let mut genres = Vec::new();
    for row in rows {
        genres.push(row?);
    }
    Ok(genres)
}

pub(crate) fn load_movie(conn: &Connection, movie_id: u64) -> Result<Option<Movie>, StorageError> {
    let sql = format!("SELECT {MOVIE_COLUMNS} FROM movies WHERE id = ?1");
    let mut movie = conn
        .query_row(&sql, params![movie_id as i64], |row| movie_from_row(row, 0))
        .optional()?;
    if let Some(ref mut movie) = movie {
        movie.genres = load_movie_genres(conn, movie_id)?;
    }
    Ok(movie)
}

pub(crate) fn load_show(conn: &Connection, show_id: u64) -> Result<Option<Show>, StorageError> {
    let sql = format!("SELECT {SHOW_COLUMNS} FROM shows WHERE id = ?1");
    let mut show = conn
        .query_row(&sql, params![show_id as i64], |row| show_from_row(row, 0))
        .optional()?;
    if let Some(ref mut show) = show {
        show.genres = load_show_genres(conn, show_id)?;
    }
    Ok(show)
}

pub(crate) fn load_episode(
    conn: &Connection,
    episode_id: u64,
) -> Result<Option<Episode>, StorageError> {
    let sql = format!("SELECT {EPISODE_COLUMNS} FROM episodes WHERE id = ?1");
    conn.query_row(&sql, params![episode_id as i64], |row| {
        episode_from_row(row, 0)
    })
    .optional()
    .map_err(StorageError::from)
}

pub(crate) fn load_credits(
    conn: &Connection,
    media_type: &str,
    media_id: u64,
) -> Result<Vec<Credit>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.name, p.tmdb_id, p.imdb_id, c.role, c.department,
                c.character_name, c.ordering
         FROM credits c
         JOIN people p ON p.id = c.person_id
         WHERE c.media_type = ?1 AND c.media_id = ?2
         ORDER BY c.ordering ASC, p.id ASC",
    )?;
    let rows = stmt.query_map(params![media_type, media_id as i64], |row| {
        let person_id: i64 = row.get(0)?;
        let tmdb: Option<i64> = row.get(2)?;
        let department: String = row.get(5)?;
        let character: String = row.get(6)?;
        Ok(Credit {
            person: Person {
                id: person_id as u64,
                name: row.get(1)?,
                tmdb_id: tmdb.map(|v| v.max(0) as u64),
                imdb_id: row.get(3)?,
                avatar: None,
            },
            avatar: None,
            role: row.get(4)?,
            department: if department.is_empty() {
                None
            } else {
                Some(department)
            },
            character: if character.is_empty() {
                None
            } else {
                Some(character)
            },
            order: row.get(7)?,
        })
    })?;
    let mut credits = Vec::new();
    for row in rows {
        credits.push(row?);
    }
    let targets: Vec<(MediaRef, ImageKind)> = credits
        .iter()
        .map(|credit| (MediaRef::Person(credit.person.id), ImageKind::Avatar))
        .collect();
    let avatars = load_art_refs(conn, &targets)?;
    for credit in &mut credits {
        let avatar = avatars
            .get(&(MediaRef::Person(credit.person.id), ImageKind::Avatar))
            .cloned();
        credit.avatar = avatar.clone();
        credit.person.avatar = avatar;
    }
    Ok(credits)
}

fn replace_movie_genres(
    conn: &Connection,
    movie_id: u64,
    genres: &[String],
) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM movie_genres WHERE movie_id = ?1",
        params![movie_id as i64],
    )?;
    let mut stmt =
        conn.prepare("INSERT OR IGNORE INTO movie_genres (movie_id, genre) VALUES (?1, ?2)")?;
    for genre in genres {
        let trimmed = genre.trim();
        if !trimmed.is_empty() {
            stmt.execute(params![movie_id as i64, trimmed])?;
        }
    }
    Ok(())
}

fn replace_show_genres(
    conn: &Connection,
    show_id: u64,
    genres: &[String],
) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM show_genres WHERE show_id = ?1",
        params![show_id as i64],
    )?;
    let mut stmt =
        conn.prepare("INSERT OR IGNORE INTO show_genres (show_id, genre) VALUES (?1, ?2)")?;
    for genre in genres {
        let trimmed = genre.trim();
        if !trimmed.is_empty() {
            stmt.execute(params![show_id as i64, trimmed])?;
        }
    }
    Ok(())
}

fn upsert_person_on(
    conn: &Connection,
    name: &str,
    tmdb_id: Option<u64>,
    imdb_id: Option<&str>,
) -> Result<(u64, bool), StorageError> {
    let trimmed = name.trim();
    let normalized = normalize_search(trimmed);
    let imdb_id = non_empty(imdb_id);
    let existing: Option<i64> = if let Some(tmdb) = tmdb_id {
        conn.query_row(
            "SELECT id FROM people WHERE tmdb_id = ?1 ORDER BY id ASC LIMIT 1",
            params![tmdb as i64],
            |row| row.get(0),
        )
        .optional()?
    } else if let Some(imdb) = imdb_id {
        conn.query_row(
            "SELECT id FROM people WHERE imdb_id = ?1 ORDER BY id ASC LIMIT 1",
            params![imdb],
            |row| row.get(0),
        )
        .optional()?
    } else {
        conn.query_row(
            "SELECT id FROM people WHERE name_search = ?1 AND lower(name) = lower(?2)
             ORDER BY id ASC LIMIT 1",
            params![normalized, trimmed],
            |row| row.get(0),
        )
        .optional()?
    };
    if let Some(id) = existing {
        let (old_name, old_tmdb, old_imdb): (String, Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT name, tmdb_id, imdb_id FROM people WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
        let new_name = if trimmed.is_empty() {
            old_name.clone()
        } else {
            trimmed.to_string()
        };
        let new_normalized = if trimmed.is_empty() {
            normalize_search(&old_name)
        } else {
            normalized.clone()
        };
        let new_tmdb = old_tmdb.or(tmdb_id.map(|v| v as i64));
        let new_imdb = old_imdb.clone().or_else(|| imdb_id.map(str::to_string));
        if new_name == old_name && new_tmdb == old_tmdb && new_imdb == old_imdb {
            return Ok((id as u64, false));
        }
        if trimmed.is_empty() {
            conn.execute(
                "UPDATE people SET
                    tmdb_id = COALESCE(tmdb_id, ?1),
                    imdb_id = COALESCE(imdb_id, ?2)
                 WHERE id = ?3",
                params![tmdb_id.map(|v| v as i64), imdb_id, id],
            )?;
        } else {
            conn.execute(
                "UPDATE people SET
                    name = ?4,
                    name_search = ?5,
                    tmdb_id = COALESCE(tmdb_id, ?1),
                    imdb_id = COALESCE(imdb_id, ?2)
                 WHERE id = ?3",
                params![
                    tmdb_id.map(|v| v as i64),
                    imdb_id,
                    id,
                    new_name,
                    new_normalized
                ],
            )?;
        }
        return Ok((id as u64, true));
    }
    conn.execute(
        "INSERT INTO people (name, name_search, tmdb_id, imdb_id)
         VALUES (?1, ?2, ?3, ?4)",
        params![trimmed, normalized, tmdb_id.map(|v| v as i64), imdb_id,],
    )?;
    Ok((conn.last_insert_rowid() as u64, true))
}

fn replace_credits_on(
    conn: &Connection,
    media_type: &str,
    media_id: u64,
    people: &[CreditInput],
) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM credits WHERE media_type = ?1 AND media_id = ?2",
        params![media_type, media_id as i64],
    )?;
    let mut stmt = conn.prepare(
        "INSERT INTO credits (
            media_type, media_id, person_id, role, department, character_name, ordering
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(media_type, media_id, person_id, role, character_name)
         DO UPDATE SET department = excluded.department, ordering = excluded.ordering",
    )?;
    for person in people {
        if person.name.trim().is_empty() {
            continue;
        }
        let (person_id, _) = upsert_person_on(conn, &person.name, person.tmdb_id, None)?;
        let role = if person.role.trim().is_empty() {
            "cast"
        } else {
            person.role.trim()
        };
        let department = person
            .department
            .as_deref()
            .map_or("", |value| value)
            .trim();
        let character = person.character.as_deref().map_or("", |value| value).trim();
        stmt.execute(params![
            media_type,
            media_id as i64,
            person_id as i64,
            role,
            department,
            character,
            person.order,
        ])?;
    }
    Ok(())
}

fn save_images_on(
    conn: &Connection,
    owner: MediaRef,
    images: &[velox_model::library::ImageInput],
    now: i64,
) -> Result<(), StorageError> {
    if images.is_empty() {
        return Ok(());
    }
    replace_images_on(conn, owner, images, now)
}

fn external_ids_compatible(
    existing_tmdb: Option<u64>,
    existing_imdb: Option<&str>,
    new_tmdb: Option<u64>,
    new_imdb: Option<&str>,
) -> bool {
    let existing_imdb = non_empty(existing_imdb);
    let new_imdb = non_empty(new_imdb);
    if let (Some(left), Some(right)) = (existing_tmdb, new_tmdb) {
        if left != right {
            return false;
        }
    }
    if let (Some(left), Some(right)) = (existing_imdb, new_imdb) {
        if left != right {
            return false;
        }
    }
    true
}

fn external_ids_match(
    existing_tmdb: Option<u64>,
    existing_imdb: Option<&str>,
    new_tmdb: Option<u64>,
    new_imdb: Option<&str>,
) -> bool {
    if !external_ids_compatible(existing_tmdb, existing_imdb, new_tmdb, new_imdb) {
        return false;
    }
    let existing_imdb = non_empty(existing_imdb);
    let new_imdb = non_empty(new_imdb);
    match (existing_tmdb, new_tmdb) {
        (Some(left), Some(right)) if left == right => return true,
        _ => {}
    }
    match (existing_imdb, new_imdb) {
        (Some(left), Some(right)) if left == right => return true,
        _ => {}
    }
    false
}

fn has_external_ids(tmdb_id: Option<u64>, imdb_id: Option<&str>) -> bool {
    tmdb_id.is_some() || non_empty(imdb_id).is_some()
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.trim().is_empty())
}

fn find_movie_by_external_ids(
    conn: &Connection,
    tmdb_id: Option<u64>,
    imdb_id: Option<&str>,
) -> Result<Option<u64>, StorageError> {
    if let Some(tmdb) = tmdb_id {
        let found: Option<i64> = conn
            .query_row(
                "SELECT id FROM movies WHERE tmdb_id = ?1 ORDER BY id ASC LIMIT 1",
                params![tmdb as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = found {
            return Ok(Some(id as u64));
        }
    }
    if let Some(imdb) = non_empty(imdb_id) {
        let found: Option<i64> = conn
            .query_row(
                "SELECT id FROM movies WHERE imdb_id = ?1 ORDER BY id ASC LIMIT 1",
                params![imdb],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = found {
            return Ok(Some(id as u64));
        }
    }
    Ok(None)
}

fn find_show_by_external_ids(
    conn: &Connection,
    tmdb_id: Option<u64>,
    imdb_id: Option<&str>,
) -> Result<Option<u64>, StorageError> {
    if let Some(tmdb) = tmdb_id {
        let found: Option<i64> = conn
            .query_row(
                "SELECT id FROM shows WHERE tmdb_id = ?1 ORDER BY id ASC LIMIT 1",
                params![tmdb as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = found {
            return Ok(Some(id as u64));
        }
    }
    if let Some(imdb) = non_empty(imdb_id) {
        let found: Option<i64> = conn
            .query_row(
                "SELECT id FROM shows WHERE imdb_id = ?1 ORDER BY id ASC LIMIT 1",
                params![imdb],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = found {
            return Ok(Some(id as u64));
        }
    }
    Ok(None)
}

fn find_movie_identity(
    conn: &Connection,
    scrape: &MovieScrape,
    file_ids: &[u64],
    origin: MatchOrigin,
) -> Result<Option<u64>, StorageError> {
    if origin == MatchOrigin::Manual {
        if has_external_ids(scrape.tmdb_id, scrape.imdb_id.as_deref()) {
            return find_movie_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref());
        }
        let key = normalize_search(&scrape.title);
        if key.is_empty() {
            return Ok(None);
        }
        let found: Option<i64> = conn
            .query_row(
                "SELECT id FROM movies
                 WHERE title_search = ?1 AND year IS ?2
                   AND match_status = 'manual'
                   AND tmdb_id IS NULL AND imdb_id IS NULL
                 ORDER BY id ASC LIMIT 1",
                params![key, scrape.year.map(|v| v as i64)],
                |row| row.get(0),
            )
            .optional()?;
        return Ok(found.map(|id| id as u64));
    }

    if let Some(id) = find_movie_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
        return Ok(Some(id));
    }
    for file_id in file_ids {
        let current: Option<i64> = conn
            .query_row(
                "SELECT mf.movie_id FROM movie_files mf
                 JOIN movies m ON m.id = mf.movie_id
                 WHERE mf.file_id = ?1 AND m.match_status != 'manual'",
                params![*file_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(movie_id) = current {
            let ids: Option<(Option<i64>, Option<String>)> = conn
                .query_row(
                    "SELECT tmdb_id, imdb_id FROM movies WHERE id = ?1",
                    params![movie_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((tmdb, imdb)) = ids {
                if external_ids_compatible(
                    tmdb.map(|v| v.max(0) as u64),
                    imdb.as_deref(),
                    scrape.tmdb_id,
                    scrape.imdb_id.as_deref(),
                ) {
                    return Ok(Some(movie_id as u64));
                }
            }
        }
    }
    let key = normalize_search(&scrape.title);
    if !key.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT id, tmdb_id, imdb_id FROM movies
             WHERE title_search = ?1 AND year IS ?2
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![key, scrape.year.map(|v| v as i64)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (id, tmdb, imdb) = row?;
            if external_ids_compatible(
                tmdb.map(|v| v.max(0) as u64),
                imdb.as_deref(),
                scrape.tmdb_id,
                scrape.imdb_id.as_deref(),
            ) {
                return Ok(Some(id as u64));
            }
        }
    }
    Ok(None)
}

fn find_show_identity(
    conn: &Connection,
    scrape: &ShowScrape,
    file_ids: &[u64],
    origin: MatchOrigin,
) -> Result<Option<u64>, StorageError> {
    if origin == MatchOrigin::Manual {
        if has_external_ids(scrape.tmdb_id, scrape.imdb_id.as_deref()) {
            return find_show_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref());
        }
        let key = normalize_search(&scrape.title);
        if key.is_empty() {
            return Ok(None);
        }
        let found: Option<i64> = conn
            .query_row(
                "SELECT id FROM shows
                 WHERE title_search = ?1 AND year IS ?2
                   AND match_status = 'manual'
                   AND tmdb_id IS NULL AND imdb_id IS NULL
                 ORDER BY id ASC LIMIT 1",
                params![key, scrape.year.map(|v| v as i64)],
                |row| row.get(0),
            )
            .optional()?;
        return Ok(found.map(|id| id as u64));
    }

    if let Some(id) = find_show_by_external_ids(conn, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
        return Ok(Some(id));
    }
    for file_id in file_ids {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT s.id, s.tmdb_id, s.imdb_id
             FROM episode_files ef
             JOIN episodes e ON e.id = ef.episode_id
             JOIN shows s ON s.id = e.show_id
             WHERE ef.file_id = ?1 AND s.match_status != 'manual'
             ORDER BY s.id ASC",
        )?;
        let rows = stmt.query_map(params![*file_id as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (show_id, tmdb, imdb) = row?;
            if external_ids_compatible(
                tmdb.map(|v| v.max(0) as u64),
                imdb.as_deref(),
                scrape.tmdb_id,
                scrape.imdb_id.as_deref(),
            ) {
                return Ok(Some(show_id as u64));
            }
        }
    }
    let key = normalize_search(&scrape.title);
    if !key.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT id, tmdb_id, imdb_id FROM shows
             WHERE title_search = ?1 AND year IS ?2
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![key, scrape.year.map(|v| v as i64)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (id, tmdb, imdb) = row?;
            if external_ids_compatible(
                tmdb.map(|v| v.max(0) as u64),
                imdb.as_deref(),
                scrape.tmdb_id,
                scrape.imdb_id.as_deref(),
            ) {
                return Ok(Some(id as u64));
            }
        }
    }
    Ok(None)
}

fn scrape_status(tmdb_id: Option<u64>, imdb_id: Option<&str>) -> MatchStatus {
    if tmdb_id.is_some() || non_empty(imdb_id).is_some() {
        MatchStatus::Auto
    } else {
        MatchStatus::Unmatched
    }
}

fn insert_movie(
    conn: &Connection,
    scrape: &MovieScrape,
    origin: MatchOrigin,
    now: i64,
) -> Result<u64, StorageError> {
    let status = if origin == MatchOrigin::Manual {
        MatchStatus::Manual
    } else {
        scrape_status(scrape.tmdb_id, scrape.imdb_id.as_deref())
    };
    let title = if scrape.title.trim().is_empty() {
        "Untitled"
    } else {
        scrape.title.as_str()
    };
    let original_title = non_empty(scrape.original_title.as_deref());
    let sort_title = sort_title_or(scrape.sort_title.as_deref(), title);
    let sort = sort_fields(&sort_title);
    let title_pinyin = sort_fields(title);
    let original_pinyin = sort_fields(original_title.unwrap_or(""));
    conn.execute(
        "INSERT INTO movies (
            title, original_title, sort_title, year, overview, runtime_ms,
            rating, tmdb_id, imdb_id, match_status, added_at_epoch_sec,
            title_search, original_search, sort_key, title_pinyin,
            title_initials, original_pinyin, original_initials
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            title,
            original_title,
            sort_title,
            scrape.year.map(|v| v as i64),
            non_empty(scrape.overview.as_deref()),
            scrape.runtime_ms.map(|v| v as i64),
            scrape.rating,
            scrape.tmdb_id.map(|v| v as i64),
            non_empty(scrape.imdb_id.as_deref()),
            match_status_str(status),
            now,
            title_search_text(title),
            original_title.map(title_search_text).unwrap_or_default(),
            sort.sort_key,
            title_pinyin.pinyin_full,
            title_pinyin.pinyin_initials,
            original_pinyin.pinyin_full,
            original_pinyin.pinyin_initials,
        ],
    )?;
    let id = conn.last_insert_rowid() as u64;
    if !scrape.genres.is_empty() {
        replace_movie_genres(conn, id, &scrape.genres)?;
    }
    if !scrape.people.is_empty() {
        replace_credits_on(conn, "movie", id, &scrape.people)?;
    }
    save_images_on(conn, MediaRef::Movie(id), &scrape.images, now)?;
    Ok(id)
}

fn insert_show(
    conn: &Connection,
    scrape: &ShowScrape,
    origin: MatchOrigin,
    now: i64,
) -> Result<u64, StorageError> {
    let status = if origin == MatchOrigin::Manual {
        MatchStatus::Manual
    } else {
        scrape_status(scrape.tmdb_id, scrape.imdb_id.as_deref())
    };
    let title = if scrape.title.trim().is_empty() {
        "Untitled"
    } else {
        scrape.title.as_str()
    };
    let original_title = non_empty(scrape.original_title.as_deref());
    let sort_title = sort_title_or(scrape.sort_title.as_deref(), title);
    let sort = sort_fields(&sort_title);
    let title_pinyin = sort_fields(title);
    let original_pinyin = sort_fields(original_title.unwrap_or(""));
    conn.execute(
        "INSERT INTO shows (
            title, original_title, sort_title, year, overview, rating,
            tmdb_id, imdb_id, match_status, added_at_epoch_sec,
            latest_episode_added_at_epoch_sec, title_search, original_search,
            sort_key, title_pinyin, title_initials, original_pinyin, original_initials
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            title,
            original_title,
            sort_title,
            scrape.year.map(|v| v as i64),
            non_empty(scrape.overview.as_deref()),
            scrape.rating,
            scrape.tmdb_id.map(|v| v as i64),
            non_empty(scrape.imdb_id.as_deref()),
            match_status_str(status),
            now,
            title_search_text(title),
            original_title.map(title_search_text).unwrap_or_default(),
            sort.sort_key,
            title_pinyin.pinyin_full,
            title_pinyin.pinyin_initials,
            original_pinyin.pinyin_full,
            original_pinyin.pinyin_initials,
        ],
    )?;
    let id = conn.last_insert_rowid() as u64;
    if !scrape.genres.is_empty() {
        replace_show_genres(conn, id, &scrape.genres)?;
    }
    if !scrape.people.is_empty() {
        replace_credits_on(conn, "show", id, &scrape.people)?;
    }
    save_images_on(conn, MediaRef::Show(id), &scrape.images, now)?;
    Ok(id)
}

struct ExistingMovie {
    title: String,
    original_title: Option<String>,
    sort_title: String,
    year: Option<i64>,
    overview: Option<String>,
    runtime_ms: Option<i64>,
    rating: Option<f64>,
    tmdb_id: Option<u64>,
    imdb_id: Option<String>,
    match_status: String,
}

fn update_movie_from_scrape_if_allowed(
    conn: &Connection,
    movie_id: u64,
    scrape: &MovieScrape,
    origin: MatchOrigin,
    now: i64,
) -> Result<bool, StorageError> {
    let old = conn.query_row(
        "SELECT title, original_title, sort_title, year, overview, runtime_ms, rating,
                tmdb_id, imdb_id, match_status
         FROM movies WHERE id = ?1",
        params![movie_id as i64],
        |row| {
            Ok(ExistingMovie {
                title: row.get(0)?,
                original_title: row.get(1)?,
                sort_title: row.get(2)?,
                year: row.get(3)?,
                overview: row.get(4)?,
                runtime_ms: row.get(5)?,
                rating: row.get(6)?,
                tmdb_id: row.get::<_, Option<i64>>(7)?.map(|v| v.max(0) as u64),
                imdb_id: row.get(8)?,
                match_status: row.get(9)?,
            })
        },
    )?;
    let manual = old.match_status == "manual";
    let new_has_external = has_external_ids(scrape.tmdb_id, scrape.imdb_id.as_deref());
    let old_has_external = has_external_ids(old.tmdb_id, old.imdb_id.as_deref());
    let allowed = match (manual, origin) {
        (true, MatchOrigin::Auto) => external_ids_match(
            old.tmdb_id,
            old.imdb_id.as_deref(),
            scrape.tmdb_id,
            scrape.imdb_id.as_deref(),
        ),
        (true, MatchOrigin::Manual) => true,
        (false, MatchOrigin::Auto) => !(!new_has_external && old_has_external),
        (false, MatchOrigin::Manual) => true,
    };
    if !allowed {
        return Ok(false);
    }
    let title = if scrape.title.trim().is_empty() {
        old.title.clone()
    } else {
        scrape.title.clone()
    };
    let original_title = non_empty(scrape.original_title.as_deref())
        .map(str::to_string)
        .or(old.original_title);
    let year = scrape.year.map(|v| v as i64).or(old.year);
    let overview = non_empty(scrape.overview.as_deref())
        .map(str::to_string)
        .or(old.overview);
    let runtime_ms = scrape.runtime_ms.map(|v| v as i64).or(old.runtime_ms);
    let rating = scrape.rating.or(old.rating);
    let tmdb_id = scrape.tmdb_id.or(old.tmdb_id);
    let imdb_id = non_empty(scrape.imdb_id.as_deref())
        .map(str::to_string)
        .or(old.imdb_id);
    let status = if manual || origin == MatchOrigin::Manual {
        MatchStatus::Manual
    } else {
        scrape_status(tmdb_id, imdb_id.as_deref())
    };
    let sort_title = non_empty(scrape.sort_title.as_deref())
        .map(str::to_string)
        .unwrap_or(old.sort_title);
    let sort = sort_fields(&sort_title);
    let title_pinyin = sort_fields(&title);
    let original_pinyin = sort_fields(original_title.as_deref().unwrap_or(""));
    conn.execute(
        "UPDATE movies SET
            title = ?1, original_title = ?2, sort_title = ?3, year = ?4,
            overview = ?5, runtime_ms = ?6, rating = ?7, tmdb_id = ?8,
            imdb_id = ?9, match_status = ?10, title_search = ?11,
            original_search = ?12, sort_key = ?13, title_pinyin = ?14,
            title_initials = ?15, original_pinyin = ?16, original_initials = ?17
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
    if !scrape.genres.is_empty() {
        replace_movie_genres(conn, movie_id, &scrape.genres)?;
    }
    if !scrape.people.is_empty() {
        replace_credits_on(conn, "movie", movie_id, &scrape.people)?;
    }
    save_images_on(conn, MediaRef::Movie(movie_id), &scrape.images, now)?;
    Ok(true)
}

struct ExistingShow {
    title: String,
    original_title: Option<String>,
    sort_title: String,
    year: Option<i64>,
    overview: Option<String>,
    rating: Option<f64>,
    tmdb_id: Option<u64>,
    imdb_id: Option<String>,
    match_status: String,
}

fn update_show_from_scrape_if_allowed(
    conn: &Connection,
    show_id: u64,
    scrape: &ShowScrape,
    origin: MatchOrigin,
    now: i64,
) -> Result<bool, StorageError> {
    let old = conn.query_row(
        "SELECT title, original_title, sort_title, year, overview, rating, tmdb_id, imdb_id, match_status
         FROM shows WHERE id = ?1",
        params![show_id as i64],
        |row| {
            Ok(ExistingShow {
                title: row.get(0)?,
                original_title: row.get(1)?,
                sort_title: row.get(2)?,
                year: row.get(3)?,
                overview: row.get(4)?,
                rating: row.get(5)?,
                tmdb_id: row.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u64),
                imdb_id: row.get(7)?,
                match_status: row.get(8)?,
            })
        },
    )?;
    let manual = old.match_status == "manual";
    let new_has_external = has_external_ids(scrape.tmdb_id, scrape.imdb_id.as_deref());
    let old_has_external = has_external_ids(old.tmdb_id, old.imdb_id.as_deref());
    let allowed = match (manual, origin) {
        (true, MatchOrigin::Auto) => external_ids_match(
            old.tmdb_id,
            old.imdb_id.as_deref(),
            scrape.tmdb_id,
            scrape.imdb_id.as_deref(),
        ),
        (true, MatchOrigin::Manual) => true,
        (false, MatchOrigin::Auto) => !(!new_has_external && old_has_external),
        (false, MatchOrigin::Manual) => true,
    };
    if !allowed {
        return Ok(false);
    }
    let title = if scrape.title.trim().is_empty() {
        old.title.clone()
    } else {
        scrape.title.clone()
    };
    let original_title = non_empty(scrape.original_title.as_deref())
        .map(str::to_string)
        .or(old.original_title);
    let year = scrape.year.map(|v| v as i64).or(old.year);
    let overview = non_empty(scrape.overview.as_deref())
        .map(str::to_string)
        .or(old.overview);
    let rating = scrape.rating.or(old.rating);
    let tmdb_id = scrape.tmdb_id.or(old.tmdb_id);
    let imdb_id = non_empty(scrape.imdb_id.as_deref())
        .map(str::to_string)
        .or(old.imdb_id);
    let status = if manual || origin == MatchOrigin::Manual {
        MatchStatus::Manual
    } else {
        scrape_status(tmdb_id, imdb_id.as_deref())
    };
    let sort_title = non_empty(scrape.sort_title.as_deref())
        .map(str::to_string)
        .unwrap_or(old.sort_title);
    let sort = sort_fields(&sort_title);
    let title_pinyin = sort_fields(&title);
    let original_pinyin = sort_fields(original_title.as_deref().unwrap_or(""));
    conn.execute(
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
    if !scrape.genres.is_empty() {
        replace_show_genres(conn, show_id, &scrape.genres)?;
    }
    if !scrape.people.is_empty() {
        replace_credits_on(conn, "show", show_id, &scrape.people)?;
    }
    save_images_on(conn, MediaRef::Show(show_id), &scrape.images, now)?;
    Ok(true)
}

fn file_eligible_for_origin(
    conn: &Connection,
    file_id: u64,
    origin: MatchOrigin,
) -> Result<bool, StorageError> {
    let state: Option<String> = conn
        .query_row(
            "SELECT match_state FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    match state {
        None => Ok(false),
        Some(state) => Ok(!(origin == MatchOrigin::Auto && state == "manual")),
    }
}

fn push_unique(list: &mut Vec<u64>, value: u64) {
    if !list.contains(&value) {
        list.push(value);
    }
}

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
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let now = now_epoch_sec();
        let mut unique_files = Vec::new();
        for file_id in file_ids {
            push_unique(&mut unique_files, *file_id);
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
                    folder: folder_of_locator(&file.locator).to_string(),
                    file_name: file_name_of_locator(&file.locator).to_string(),
                    resolution: resolution_bucket(file.metadata.width, file.metadata.height),
                    bit_rate_bps: effective_bit_rate(
                        file.metadata.size_bytes,
                        file.metadata.duration_ms,
                        probed_bit_rate,
                    ),
                    has_atmos,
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
                "SELECT {qualified_columns}, s.name, s.available
                 FROM movie_files mf
                 JOIN library_files lf ON lf.id = mf.file_id
                 JOIN sources s ON s.id = lf.source_id
                 WHERE mf.movie_id = ?1
                 ORDER BY mf.added_at_epoch_sec ASC, lf.id ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![movie_id as i64], |row| {
                let file = file_from_row(row, 0)?;
                let source_name: String = row.get(FILE_COLUMN_COUNT)?;
                let source_available = row.get::<_, i64>(FILE_COLUMN_COUNT + 1)? != 0;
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
                ) = row?;
                let folder = folder_of_locator(&file.locator).to_string();
                let file_name = file_name_of_locator(&file.locator).to_string();
                let resolution = resolution_bucket(file.metadata.width, file.metadata.height);
                let bit_rate_bps = effective_bit_rate(
                    file.metadata.size_bytes,
                    file.metadata.duration_ms,
                    probed_bit_rate,
                );
                list.push(MovieVersion {
                    file,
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
                });
            }
            list
        };
        let file_ids: Vec<u64> = versions.iter().map(|version| version.file.id).collect();
        let tracks = load_tracks_for_files(&conn, &file_ids)?;
        for version in &mut versions {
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
            candidate: FileCandidate,
        }
        let mut files_by_episode: HashMap<u64, Vec<EpisodeFile>> = HashMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT ef.episode_id, lf.id, lf.locator, lf.duration_ms, s.name, s.available,
                        lf.width, lf.height, lf.hdr_format, lf.bit_rate_bps, lf.size_bytes,
                        ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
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
        Ok(Some(ShowDetail {
            show,
            seasons: season_details,
            people,
            poster,
            backdrop,
            logo,
            next_up,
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
