use crate::category::is_animation_genre;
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
    runtime_ms, rating, tmdb_id, imdb_id, match_status, added_at_epoch_sec, needs_completion";
pub(crate) const SHOW_COLUMNS: &str = "id, title, original_title, sort_title, year, overview, \
    rating, tmdb_id, imdb_id, match_status, added_at_epoch_sec, needs_completion";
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
        needs_completion: row.get::<_, i64>(offset + 12)? != 0,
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
        needs_completion: row.get::<_, i64>(offset + 11)? != 0,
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
    let animation = genres.iter().any(|genre| is_animation_genre(genre));
    conn.execute(
        "UPDATE movies SET is_animation = ?1 WHERE id = ?2",
        params![animation, movie_id as i64],
    )?;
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
    let animation = genres.iter().any(|genre| is_animation_genre(genre));
    conn.execute(
        "UPDATE shows SET is_animation = ?1 WHERE id = ?2",
        params![animation, show_id as i64],
    )?;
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

fn server_wrote(conn: &Connection, owner_type: &str, id: u64) -> Result<bool, StorageError> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM server_items WHERE owner_type = ?1 AND owner_id = ?2)",
        )?
        .query_row(params![owner_type, id as i64], |row| row.get(0))?)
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

/// Takes files off their movie when it is not the one `scrape` describes.
/// Used for files that shared a movie with what turned out to be another film.
/// Returns how many links were removed.
pub(crate) fn leave_other_movie(
    conn: &Connection,
    file_ids: &[u64],
    scrape: &MovieScrape,
) -> Result<usize, StorageError> {
    let title = normalize_search(&scrape.title);
    let mut leaving = Vec::new();
    for file_id in file_ids {
        let current = conn
            .query_row(
                "SELECT m.title_search, m.year, m.tmdb_id, m.imdb_id FROM movie_files mf
                 JOIN movies m ON m.id = mf.movie_id
                 WHERE mf.file_id = ?1",
                params![*file_id as i64],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((old_title, year, tmdb, imdb)) = current else {
            continue;
        };
        let tmdb = tmdb.map(|v| v.max(0) as u64);
        let same_year = match (year, scrape.year) {
            (Some(left), Some(right)) => left == i64::from(right),
            _ => true,
        };
        let same_title = old_title == title
            && same_year
            && external_ids_compatible(
                tmdb,
                imdb.as_deref(),
                scrape.tmdb_id,
                scrape.imdb_id.as_deref(),
            );
        let same_ids = external_ids_match(
            tmdb,
            imdb.as_deref(),
            scrape.tmdb_id,
            scrape.imdb_id.as_deref(),
        );
        if !same_title && !same_ids {
            leaving.push(*file_id);
        }
    }
    crate::links::disconnect_auto_links_in_tx(conn, &leaving)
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
    if let Some(id) = same_file::movie(conn, file_ids)? {
        return Ok(Some(id));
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
    find_movie_by_original_title(conn, scrape)
}

/// The film of the same year whose title is this one's original title, or the
/// other way round.
fn find_movie_by_original_title(
    conn: &Connection,
    scrape: &MovieScrape,
) -> Result<Option<u64>, StorageError> {
    let Some(year) = scrape.year else {
        return Ok(None);
    };
    if !same_file::any_server(conn)? {
        return Ok(None);
    }
    let title = title_search_text(&scrape.title);
    let original = non_empty(scrape.original_title.as_deref()).map(title_search_text);
    let mut stmt = conn.prepare_cached(
        // Two selects, so that each uses its index.
        "SELECT id, tmdb_id, imdb_id FROM movies
         WHERE original_search = ?2 AND year = ?1 AND ?2 != ''
         UNION
         SELECT id, tmdb_id, imdb_id FROM movies
         WHERE title_search = ?3 AND year = ?1 AND ?3 != ''
         ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(
        params![i64::from(year), title, original.unwrap_or_default()],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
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
    for chunk in file_ids.chunks(500) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let sql = format!(
            "SELECT DISTINCT s.id, s.tmdb_id, s.imdb_id
             FROM episode_files ef
             JOIN episodes e ON e.id = ef.episode_id
             JOIN shows s ON s.id = e.show_id
             WHERE ef.file_id IN ({placeholders}) AND s.match_status != 'manual'
             ORDER BY s.id ASC"
        );
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        for file_id in chunk {
            values.push(rusqlite::types::Value::Integer(*file_id as i64));
        }
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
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
    if let Some(id) = same_file::show(conn, file_ids)? {
        return Ok(Some(id));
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

/// A show known by its names: one with the same title and year, or else the
/// only one of that title without external ids, as long as either side has no
/// year. Later seasons often carry their own year or none.
fn find_named_show(
    conn: &Connection,
    scrape: &ShowScrape,
    by_name: crate::ShowByName,
    file_ids: &[u64],
    origin: MatchOrigin,
) -> Result<Option<u64>, StorageError> {
    if by_name.season_year.is_some() {
        let dated = ShowScrape {
            year: by_name.season_year,
            ..scrape.clone()
        };
        if let Some(id) = find_show_identity(conn, &dated, file_ids, origin)? {
            return Ok(Some(id));
        }
    }
    if let Some(id) = find_show_identity(conn, scrape, file_ids, origin)? {
        return Ok(Some(id));
    }
    let key = normalize_search(&scrape.title);
    if key.is_empty() {
        return Ok(None);
    }
    let mut stmt = conn.prepare(
        "SELECT id, year FROM shows
         WHERE title_search = ?1
           AND ((tmdb_id IS NULL AND imdb_id IS NULL)
             OR id IN (SELECT owner_id FROM server_items WHERE owner_type = 'show'))
         LIMIT 2",
    )?;
    let found = stmt
        .query_map(params![key], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match found.as_slice() {
        [(id, year)] if year.is_none() || scrape.year.is_none() => Some(*id as u64),
        _ => None,
    })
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
    // A server's details outrank what file names alone say, and a local NFO or
    // metadata service outranks them.
    let allowed = match origin {
        MatchOrigin::Auto if !manual && server_wrote(conn, "movie", movie_id)? => {
            new_has_external || non_empty(scrape.overview.as_deref()).is_some()
        }
        _ => allowed,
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
    // A server's details outrank what file names alone say, and a local NFO or
    // metadata service outranks them.
    let allowed = match origin {
        MatchOrigin::Auto if !manual && server_wrote(conn, "show", show_id)? => {
            new_has_external || non_empty(scrape.overview.as_deref()).is_some()
        }
        _ => allowed,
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

mod access;
mod complete;
mod completion;
mod detail;
mod same_file;
mod server;
mod server_progress;
pub(crate) use same_file::episodes as same_file_episodes;
pub(crate) use server::revert_server_metadata;
pub use server::{ServerEntry, ServerFile, ServerImageRef, ServerPageReport, ServerPlayed};
pub use server_progress::{LocalPlayed, ServerProgressRow, ServerStateWrite};
mod write;

pub(crate) use write::{
    write_episode_scrape_in_tx, write_movie_match_in_tx, write_season_scrape_in_tx,
    write_show_match_in_tx,
};
