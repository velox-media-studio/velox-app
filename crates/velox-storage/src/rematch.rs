//! Changes the user makes to what files were matched as. Each one is a single
//! transaction that marks the files `manual` and can be taken back.

mod undo;

pub use undo::RematchUndo;

use crate::util::{bump_revision, now_epoch_sec};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use undo::Scope;
use velox_model::library::{
    EpisodeScrape, MatchOrigin, MovieScrape, SeasonScrape, ShowFile, ShowScrape,
};

/// A film the user described, without a metadata id.
#[derive(Debug, Clone, Default)]
pub struct CustomFilm {
    pub title: String,
    pub year: Option<u16>,
    pub genre: Option<String>,
    pub overview: Option<String>,
    /// A picture already stored in the image cache.
    pub cover: Option<CustomCover>,
}

#[derive(Debug, Clone)]
pub struct CustomCover {
    pub local_path: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
}

/// One change, with everything it needs already fetched.
#[derive(Debug, Clone)]
pub enum Rematch {
    Movie {
        files: Vec<(u64, Option<u32>)>,
        scrape: Box<MovieScrape>,
    },
    Show {
        files: Vec<ShowFile>,
        scrape: Box<ShowScrape>,
        seasons: Vec<(SeasonScrape, Vec<EpisodeScrape>)>,
        /// Titles for specials the metadata does not describe, by episode
        /// number. An episode that has a title keeps it.
        special_titles: Vec<(u32, String)>,
    },
    Custom {
        files: Vec<(u64, Option<u32>)>,
        film: CustomFilm,
    },
    /// Moves files out of a film into a new one named after them.
    Split {
        movie_id: u64,
        file_ids: Vec<u64>,
        title: String,
        year: Option<u16>,
    },
    RestoreAuto {
        file_ids: Vec<u64>,
    },
    Mute {
        group_id: u64,
        muted: bool,
    },
}

/// A file linked to a movie or a show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedFile {
    pub file_id: u64,
    /// The season and episode, for a show.
    pub episode: Option<(u32, u32)>,
}

/// A manual decision, in terms that hold on another device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualMatch {
    pub source_id: u64,
    pub path: String,
    pub changed_at_ms: i64,
    pub decision: ManualDecision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualDecision {
    /// Automatic matching was restored.
    Automatic,
    Movie {
        tmdb_id: u64,
    },
    Episode {
        show_tmdb_id: Option<u64>,
        season: u32,
        episode: u32,
    },
    Custom {
        title: String,
        year: Option<u16>,
        genres: Vec<String>,
        overview: Option<String>,
    },
    /// Taken out of its title and not given another.
    Unlinked,
}

impl VeloxDatabase {
    /// Makes one change. Either all of it happens or nothing does.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn rematch(&self, change: &Rematch) -> Result<RematchUndo, StorageError> {
        let mut conn = self.write_conn()?;
        let mut tx = conn.transaction()?;
        let mut scope = Scope::default();
        scope.files.extend(files_of(&tx, change)?);
        undo::widen(&tx, &mut scope)?;
        // What already waits to be synced is not part of this change.
        let records = crate::sync::collect_waiting(&tx)?;
        // Run it once to learn which titles and records it ends up in, then
        // take that back and copy them before running it for real.
        let written = {
            let dry = tx.savepoint()?;
            apply(&dry, change)?;
            undo::widen(&dry, &mut scope)?;
            crate::sync::written_since(&dry, &records)?
        };
        let before = undo::capture(&tx, scope)?;
        let written = crate::sync::before_change(&tx, written)?;
        apply(&tx, change)?;
        let mut undo = before.finish(&tx)?;
        undo.records = crate::sync::after_change(&tx, written)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(undo)
    }

    /// Takes a change back. Returns false if it is out of date.
    pub fn undo_rematch(&self, undo: &RematchUndo) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let restored = undo::restore(&tx, undo)?;
        if restored {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(restored)
    }

    /// The present files of a movie or a show.
    pub fn matched_files(&self, movie: bool, id: u64) -> Result<Vec<MatchedFile>, StorageError> {
        let conn = self.read_conn()?;
        let sql = if movie {
            "SELECT f.id, NULL, NULL FROM movie_files mf
             JOIN library_files f ON f.id = mf.file_id
             WHERE mf.movie_id = ?1 ORDER BY f.locator"
        } else {
            "SELECT f.id, e.season_number, e.episode_number FROM episode_files ef
             JOIN episodes e ON e.id = ef.episode_id
             JOIN library_files f ON f.id = ef.file_id
             WHERE e.show_id = ?1
             ORDER BY e.season_number, e.episode_number, f.locator"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params![id as i64], |row| {
            let season: Option<u32> = row.get(1)?;
            Ok(MatchedFile {
                file_id: row.get::<_, i64>(0)? as u64,
                episode: season.zip(row.get(2)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The part number of each file that belongs to a movie.
    pub fn movie_parts(&self, file_ids: &[u64]) -> Result<HashMap<u64, Option<u32>>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare("SELECT part FROM movie_files WHERE file_id = ?1")?;
        let mut parts = HashMap::new();
        for &id in file_ids {
            if let Some(part) = stmt.query_row([id as i64], |row| row.get(0)).optional()? {
                parts.insert(id, part);
            }
        }
        Ok(parts)
    }

    /// The `(season, episode)` pairs each file has in the show with this
    /// metadata id, in order.
    pub fn episodes_in_show(
        &self,
        file_ids: &[u64],
        tmdb_id: u64,
    ) -> Result<HashMap<u64, Vec<(u32, u32)>>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT e.season_number, e.episode_number FROM episode_files ef
             JOIN episodes e ON e.id = ef.episode_id
             JOIN shows s ON s.id = e.show_id
             WHERE ef.file_id = ?1 AND s.tmdb_id = ?2
             ORDER BY e.season_number, e.episode_number",
        )?;
        let mut found = HashMap::new();
        for &id in file_ids {
            let spots = stmt
                .query_map(params![id as i64, tmdb_id as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<Vec<(u32, u32)>, _>>()?;
            if !spots.is_empty() {
                found.insert(id, spots);
            }
        }
        Ok(found)
    }

    /// The highest special the show with this metadata id has, not counting
    /// those only the files in `except` are linked to.
    pub fn last_special(&self, tmdb_id: u64, except: &[u64]) -> Result<u32, StorageError> {
        let conn = self.read_conn()?;
        let except = except
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        Ok(conn.query_row(
            &format!(
                "SELECT COALESCE(MAX(e.episode_number), 0) FROM episodes e
                 JOIN shows s ON s.id = e.show_id
                 WHERE s.tmdb_id = ?1 AND e.season_number = 0
                   AND (NOT EXISTS (SELECT 1 FROM episode_files f WHERE f.episode_id = e.id)
                        OR EXISTS (SELECT 1 FROM episode_files f
                                   WHERE f.episode_id = e.id AND f.file_id NOT IN ({except})))"
            ),
            [tmdb_id as i64],
            |row| row.get(0),
        )?)
    }

    /// Makes unmuted unrecognized files wait for matching again. Returns the
    /// sources that have any.
    pub fn retry_unrecognized(&self) -> Result<Vec<u64>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        crate::links::retry_review_files_in_tx(&tx)?;
        tx.execute(
            "UPDATE review_groups SET last_attempt_at_epoch_sec = 0 WHERE muted = 0",
            [],
        )?;
        let sources = {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT source_id FROM review_groups WHERE muted = 0 ORDER BY source_id",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
            rows.map(|row| row.map(|id| id as u64))
                .collect::<Result<Vec<_>, _>>()?
        };
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(sources)
    }

    /// Every file the user decided about, oldest decision first.
    pub fn list_manual_matches(&self) -> Result<Vec<ManualMatch>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT f.id, f.source_id, f.locator, f.match_changed_at_ms, f.match_state,
                    m.id, m.tmdb_id, m.title, m.year, m.overview
             FROM present_files f
             LEFT JOIN movie_files mf ON mf.file_id = f.id
             LEFT JOIN movies m ON m.id = mf.movie_id
             WHERE f.match_changed_at_ms IS NOT NULL
             ORDER BY f.match_changed_at_ms, f.id",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let file_id: i64 = row.get(0)?;
            let manual = row.get::<_, String>(4)? == "manual";
            let movie: Option<i64> = row.get(5)?;
            let mut decisions = Vec::new();
            if !manual {
                decisions.push(ManualDecision::Automatic);
            } else if let Some(movie_id) = movie {
                decisions.push(match row.get::<_, Option<i64>>(6)? {
                    Some(tmdb_id) => ManualDecision::Movie {
                        tmdb_id: tmdb_id as u64,
                    },
                    None => {
                        let mut genres = conn.prepare(
                            "SELECT genre FROM movie_genres WHERE movie_id = ?1 ORDER BY genre",
                        )?;
                        let genres = genres
                            .query_map([movie_id], |row| row.get(0))?
                            .collect::<Result<_, _>>()?;
                        ManualDecision::Custom {
                            title: row.get(7)?,
                            year: row.get(8)?,
                            genres,
                            overview: row.get(9)?,
                        }
                    }
                });
            } else {
                let mut episodes = conn.prepare(
                    "SELECT s.tmdb_id, e.season_number, e.episode_number FROM episode_files ef
                     JOIN episodes e ON e.id = ef.episode_id
                     JOIN shows s ON s.id = e.show_id
                     WHERE ef.file_id = ?1 ORDER BY e.season_number, e.episode_number",
                )?;
                let found = episodes.query_map([file_id], |row| {
                    Ok(ManualDecision::Episode {
                        show_tmdb_id: row.get::<_, Option<i64>>(0)?.map(|id| id as u64),
                        season: row.get(1)?,
                        episode: row.get(2)?,
                    })
                })?;
                for decision in found {
                    decisions.push(decision?);
                }
                if decisions.is_empty() {
                    decisions.push(ManualDecision::Unlinked);
                }
            }
            for decision in decisions {
                out.push(ManualMatch {
                    source_id: row.get::<_, i64>(1)? as u64,
                    path: row.get(2)?,
                    changed_at_ms: row.get(3)?,
                    decision,
                });
            }
        }
        Ok(out)
    }
}

fn files_of(conn: &Connection, change: &Rematch) -> Result<Vec<u64>, StorageError> {
    Ok(match change {
        Rematch::Movie { files, .. } | Rematch::Custom { files, .. } => {
            files.iter().map(|(id, _)| *id).collect()
        }
        Rematch::Show { files, .. } => files.iter().map(|file| file.file_id).collect(),
        Rematch::Split { file_ids, .. } | Rematch::RestoreAuto { file_ids } => file_ids.clone(),
        Rematch::Mute { group_id, .. } => {
            let mut stmt =
                conn.prepare("SELECT file_id FROM review_group_files WHERE group_id = ?1")?;
            let rows = stmt.query_map([*group_id as i64], |row| row.get::<_, i64>(0))?;
            rows.map(|row| row.map(|id| id as u64))
                .collect::<Result<_, _>>()?
        }
    })
}

fn require_files(
    conn: &Connection,
    ids: impl IntoIterator<Item = u64>,
) -> Result<(), StorageError> {
    let mut any = false;
    for id in ids {
        any = true;
        let found: Option<i64> = conn
            .query_row(
                "SELECT id FROM present_files WHERE id = ?1",
                [id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if found.is_none() {
            return Err(StorageError::NotFound { entity: "file", id });
        }
    }
    if !any {
        return Err(StorageError::InvalidState("no files were chosen".into()));
    }
    Ok(())
}

fn apply(conn: &Connection, change: &Rematch) -> Result<(), StorageError> {
    let now = now_epoch_sec();
    match change {
        Rematch::Movie { files, scrape } => {
            require_files(conn, files.iter().map(|(id, _)| *id))?;
            crate::media::write_movie_match_in_tx(conn, files, scrape, MatchOrigin::Manual, now)?;
        }
        Rematch::Show {
            files,
            scrape,
            seasons,
            special_titles,
        } => {
            require_files(conn, files.iter().map(|file| file.file_id))?;
            let (outcome, _) = crate::media::write_show_match_in_tx(
                conn,
                files,
                scrape,
                MatchOrigin::Manual,
                None,
                now,
            )?;
            let show = outcome
                .item
                .ok_or_else(|| StorageError::InvalidState("no episode was chosen".into()))?;
            for (season, episodes) in seasons {
                crate::media::write_season_scrape_in_tx(conn, show.id, season, now)?;
                for episode in episodes {
                    crate::media::write_episode_scrape_in_tx(
                        conn,
                        show.id,
                        season.season_number,
                        episode,
                        now,
                    )?;
                }
            }
            for (number, title) in special_titles {
                conn.execute(
                    "UPDATE episodes SET title = ?3
                     WHERE show_id = ?1 AND season_number = 0 AND episode_number = ?2
                       AND trim(title) = ''",
                    params![show.id as i64, number, title],
                )?;
            }
        }
        Rematch::Custom { files, film } => apply_custom(conn, files, film, now)?,
        Rematch::Split {
            movie_id,
            file_ids,
            title,
            year,
        } => {
            require_files(conn, file_ids.iter().copied())?;
            crate::links::split_movie_in_tx(conn, *movie_id, file_ids, title, *year)?;
        }
        Rematch::RestoreAuto { file_ids } => {
            require_files(conn, file_ids.iter().copied())?;
            crate::links::restore_auto_match_in_tx(conn, file_ids)?;
        }
        Rematch::Mute { group_id, muted } => {
            let changed = conn.execute(
                "UPDATE review_groups SET muted = ?2 WHERE id = ?1",
                params![*group_id as i64, *muted as i64],
            )?;
            if changed == 0 {
                return Err(StorageError::NotFound {
                    entity: "review group",
                    id: *group_id,
                });
            }
        }
    }
    Ok(())
}

fn apply_custom(
    conn: &Connection,
    files: &[(u64, Option<u32>)],
    film: &CustomFilm,
    now: i64,
) -> Result<(), StorageError> {
    require_files(conn, files.iter().map(|(id, _)| *id))?;
    let title = film.title.trim();
    if title.is_empty() {
        return Err(StorageError::InvalidData("a title is needed".into()));
    }
    let genres: Vec<String> = film.genre.iter().cloned().collect();
    let scrape = MovieScrape {
        title: title.to_string(),
        year: film.year,
        overview: film.overview.clone(),
        genres,
        original_title: None,
        sort_title: None,
        runtime_ms: None,
        rating: None,
        tmdb_id: None,
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    };
    let (outcome, _) =
        crate::media::write_movie_match_in_tx(conn, files, &scrape, MatchOrigin::Manual, now)?;
    let movie = outcome
        .item
        .ok_or_else(|| StorageError::InvalidState("the film was not written".into()))?;
    // A film of the same name may have been there already: what the user
    // just typed replaces what it had, blanks included.
    let overview = film
        .overview
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    conn.execute(
        "UPDATE movies SET year = ?2, overview = ?3 WHERE id = ?1",
        params![movie.id as i64, film.year, overview],
    )?;
    if film.genre.is_none() {
        conn.execute(
            "DELETE FROM movie_genres WHERE movie_id = ?1",
            [movie.id as i64],
        )?;
    }
    if let Some(cover) = &film.cover {
        conn.execute(
            "DELETE FROM images WHERE owner_type = 'movie' AND owner_id = ?1
               AND user_generated != 0",
            [movie.id as i64],
        )?;
        // Ranked ahead of any picture found beside the files.
        conn.execute(
            "INSERT INTO images (
                owner_type, owner_id, kind, local_path, width, height, size_bytes,
                last_used_at_epoch_sec, user_generated, created_at_epoch_sec, sidecar_rank
             ) VALUES ('movie', ?1, 'poster', ?2, ?3, ?4, ?5, ?6, 1, ?6, -1)",
            params![
                movie.id as i64,
                cover.local_path,
                cover.width,
                cover.height,
                cover.size_bytes as i64,
                now,
            ],
        )?;
    }
    Ok(())
}
