//! What a playlist is built from: a show's episodes, a movie's parts and the
//! other videos beside it, and which file of each to play.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use velox_model::library::{
    is_in_progress, ArtRef, ImageKind, MediaRef, ResolutionBucket, WATCHED_PERCENT,
};

use crate::progress::resume_position_on;
use crate::selection::{choose_file, effective_bit_rate, FileCandidate};
use crate::{StorageError, VeloxDatabase};

/// One file that can play an entry of a playlist.
#[derive(Debug, Clone)]
pub struct PlaylistFile {
    pub file_id: u64,
    pub source_id: u64,
    pub path: String,
    pub folder: String,
    pub duration_ms: Option<u64>,
    /// Whether this file has been watched.
    pub watched: bool,
    /// Whether this file stopped part way. Only then can any version resume.
    pub in_progress: bool,
    candidate: FileCandidate,
}

impl PlaylistFile {
    pub fn source_available(&self) -> bool {
        self.candidate.available
    }

    /// What later entries try to match when this file is the one started.
    pub fn profile(&self) -> FileProfile {
        FileProfile {
            source_id: self.source_id,
            folder: self.folder.clone(),
            resolution: self.candidate.resolution,
        }
    }
}

/// Where the started file is and how sharp it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileProfile {
    pub source_id: u64,
    pub folder: String,
    pub resolution: Option<ResolutionBucket>,
}

/// Picks the file to play.
///
/// Among files whose source is online: same source, folder and resolution as
/// `profile`, then same source and resolution, then same source. With no such
/// file, the library's usual choice, which prefers online files.
pub fn choose_playlist_file<'a>(
    files: &[&'a PlaylistFile],
    profile: Option<&FileProfile>,
) -> Option<&'a PlaylistFile> {
    let pick = |subset: &[&'a PlaylistFile]| {
        let candidates: Vec<FileCandidate> =
            subset.iter().map(|file| file.candidate.clone()).collect();
        let chosen = choose_file(&candidates)?.file_id;
        subset.iter().copied().find(|file| file.file_id == chosen)
    };
    if let Some(profile) = profile {
        type Tier = fn(&PlaylistFile, &FileProfile) -> bool;
        let tiers: [Tier; 3] = [
            |file, like| {
                file.source_id == like.source_id
                    && file.folder == like.folder
                    && file.candidate.resolution == like.resolution
            },
            |file, like| {
                file.source_id == like.source_id && file.candidate.resolution == like.resolution
            },
            |file, like| file.source_id == like.source_id,
        ];
        for tier in tiers {
            let matching: Vec<&PlaylistFile> = files
                .iter()
                .copied()
                .filter(|file| file.source_available() && tier(file, profile))
                .collect();
            if !matching.is_empty() {
                return pick(&matching);
            }
        }
    }
    pick(files)
}

#[derive(Debug, Clone)]
pub struct PlaylistEpisode {
    pub episode_id: u64,
    pub season_number: u32,
    pub episode_number: u32,
    pub title: String,
    pub files: Vec<PlaylistFile>,
}

/// The episodes one playlist can hold, in order: every regular season, or the
/// specials alone. Only episodes with a file in the library are included.
#[derive(Debug, Clone)]
pub struct PlaylistShow {
    pub show_id: u64,
    pub title: String,
    pub episodes: Vec<PlaylistEpisode>,
    /// Where each episode is in `episodes`.
    places: HashMap<u64, usize>,
    /// How many of these episodes each file holds.
    holds: HashMap<u64, usize>,
}

impl PlaylistShow {
    /// The playlist's entries as indexes into `episodes`. Episodes held by one
    /// file make one entry.
    ///
    /// `start` is the episode asked for and `start_file` the file chosen for
    /// it; which episodes share an entry follows the file that would play.
    pub fn entries(&self, start: u64, start_file: Option<u64>) -> Vec<Vec<usize>> {
        let mut holding: HashMap<u64, Vec<usize>> = HashMap::new();
        for (index, episode) in self.episodes.iter().enumerate() {
            for file in &episode.files {
                holding.entry(file.file_id).or_default().push(index);
            }
        }
        let start_index = self
            .episodes
            .iter()
            .position(|episode| episode.episode_id == start);
        let started = start_index.and_then(|index| {
            let files: Vec<&PlaylistFile> = self.episodes[index].files.iter().collect();
            start_file
                .and_then(|id| files.iter().copied().find(|file| file.file_id == id))
                .or_else(|| choose_playlist_file(&files, None))
        });
        let profile = started.map(PlaylistFile::profile);
        // The started file's episodes stay together even when an earlier one
        // of them would rather play another version.
        let started_group: Vec<usize> = started
            .and_then(|file| holding.get(&file.file_id).cloned())
            .unwrap_or_default();

        let mut taken = vec![false; self.episodes.len()];
        let mut entries = Vec::new();
        for index in 0..self.episodes.len() {
            if taken[index] {
                continue;
            }
            let group: Vec<usize> = if started_group.contains(&index) {
                started_group.clone()
            } else {
                let files: Vec<&PlaylistFile> = self.episodes[index].files.iter().collect();
                choose_playlist_file(&files, profile.as_ref())
                    .and_then(|file| holding.get(&file.file_id))
                    .map(|shared| {
                        shared
                            .iter()
                            .copied()
                            .filter(|&other| {
                                other >= index && !taken[other] && !started_group.contains(&other)
                            })
                            .collect()
                    })
                    .unwrap_or_else(|| vec![index])
            };
            for &other in &group {
                taken[other] = true;
            }
            entries.push(group);
        }
        entries
    }

    pub fn episode(&self, episode_id: u64) -> Option<&PlaylistEpisode> {
        self.places
            .get(&episode_id)
            .map(|&index| &self.episodes[index])
    }

    /// The files that play exactly the episodes of one entry.
    pub fn entry_files(&self, episode_ids: &[u64]) -> Vec<&PlaylistFile> {
        let mut places: Vec<usize> = episode_ids
            .iter()
            .filter_map(|id| self.places.get(id).copied())
            .collect();
        if places.len() != episode_ids.len() {
            return Vec::new();
        }
        places.sort_unstable();
        let mut in_entry: HashMap<u64, usize> = HashMap::new();
        let mut files = Vec::new();
        for index in places {
            for file in &self.episodes[index].files {
                let count = in_entry.entry(file.file_id).or_default();
                *count += 1;
                if *count == episode_ids.len() && self.holds[&file.file_id] == episode_ids.len() {
                    files.push(file);
                }
            }
        }
        files
    }
}

/// A movie's files with their part numbers.
#[derive(Debug, Clone)]
pub struct PlaylistMovie {
    pub movie_id: u64,
    pub title: String,
    pub files: Vec<(Option<u32>, PlaylistFile)>,
}

impl PlaylistMovie {
    /// The part numbers that make up the version `file_id` belongs to: every
    /// part in order for a split file, otherwise only the whole film.
    pub fn parts(&self, file_id: u64) -> Vec<Option<u32>> {
        let own = self
            .files
            .iter()
            .find(|(_, file)| file.file_id == file_id)
            .and_then(|(part, _)| *part);
        if own.is_none() {
            return vec![None];
        }
        let mut parts: Vec<u32> = self.files.iter().filter_map(|(part, _)| *part).collect();
        parts.sort_unstable();
        parts.dedup();
        parts.into_iter().map(Some).collect()
    }

    /// The files that can play one part.
    pub fn part_files(&self, part: Option<u32>) -> Vec<&PlaylistFile> {
        self.files
            .iter()
            .filter(|(own, _)| *own == part)
            .map(|(_, file)| file)
            .collect()
    }
}

const FILE_COLUMNS: &str = "f.id, f.source_id, f.locator, f.folder, f.width, f.height,
    f.hdr_format, f.bit_rate_bps, f.size_bytes, f.duration_ms, s.available,
    ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec, ps.position_ms,
    ps.duration_ms, ps.watched";

fn file_from_row(row: &rusqlite::Row<'_>, first: usize) -> rusqlite::Result<PlaylistFile> {
    let number = |offset: usize| row.get::<_, Option<i64>>(first + offset);
    let positive = |offset: usize| -> rusqlite::Result<Option<u64>> {
        Ok(number(offset)?
            .filter(|value| *value > 0)
            .map(|value| value as u64))
    };
    let file_id = row.get::<_, i64>(first)? as u64;
    let width = number(4)?.map(|value| value.max(0) as u32);
    let height = number(5)?.map(|value| value.max(0) as u32);
    let hdr: Option<String> = row.get(first + 6)?;
    let size = row.get::<_, i64>(first + 8)?.max(0) as u64;
    let duration_ms = positive(9)?;
    let updated = number(12)?;
    let position = number(13)?.unwrap_or(0);
    let saved_duration = number(14)?.unwrap_or(0);
    let watched = number(15)?.unwrap_or(0) != 0
        || (saved_duration > 0
            && position.saturating_mul(100)
                >= saved_duration.saturating_mul(WATCHED_PERCENT as i64));
    Ok(PlaylistFile {
        file_id,
        source_id: row.get::<_, i64>(first + 1)? as u64,
        path: row.get(first + 2)?,
        folder: row.get(first + 3)?,
        duration_ms,
        watched,
        in_progress: is_in_progress(position.max(0) as u64, saved_duration.max(0) as u64),
        candidate: FileCandidate {
            file_id,
            available: row.get::<_, i64>(first + 10)? != 0,
            resolution: velox_model::library::resolution_bucket(width, height),
            hdr_format: hdr.as_deref().and_then(crate::util::hdr_from_str),
            bit_rate_bps: effective_bit_rate(size, duration_ms, positive(7)?),
            last_played_at: number(11)?,
            updated_at: updated.unwrap_or(0),
            duration_ms,
        },
    })
}

fn movie_on(conn: &Connection, movie_id: u64) -> Result<Option<PlaylistMovie>, StorageError> {
    let title: Option<String> = conn
        .query_row(
            "SELECT title FROM movies WHERE id = ?1",
            params![movie_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    let Some(title) = title else {
        return Ok(None);
    };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT mf.part, {FILE_COLUMNS}
         FROM movie_files mf
         CROSS JOIN library_files f ON f.id = mf.file_id
         JOIN sources s ON s.id = f.source_id
         LEFT JOIN play_states ps ON ps.file_id = f.id
         WHERE mf.movie_id = ?1
         ORDER BY f.id"
    ))?;
    let files = stmt
        .query_map(params![movie_id as i64], |row| {
            let part = row.get::<_, Option<i64>>(0)?.map(|part| part.max(0) as u32);
            Ok((part, file_from_row(row, 1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Some(PlaylistMovie {
        movie_id,
        title,
        files,
    }))
}

impl VeloxDatabase {
    /// The show an episode belongs to, with everything its playlist needs, in
    /// one pass over the episodes. `None` when there is no such episode.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn playlist_show(&self, episode_id: u64) -> Result<Option<PlaylistShow>, StorageError> {
        let conn = self.read_conn()?;
        let found: Option<(i64, i64, String)> = conn
            .query_row(
                "SELECT e.show_id, e.season_number, sh.title
                 FROM episodes e JOIN shows sh ON sh.id = e.show_id
                 WHERE e.id = ?1",
                params![episode_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((show_id, season, title)) = found else {
            return Ok(None);
        };
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT e.id, e.season_number, e.episode_number, e.title, {FILE_COLUMNS}
             FROM episodes e
             CROSS JOIN episode_files ef ON ef.episode_id = e.id
             CROSS JOIN library_files f ON f.id = ef.file_id
             JOIN sources s ON s.id = f.source_id
             LEFT JOIN play_states ps ON ps.file_id = f.id
             WHERE e.show_id = ?1 AND (e.season_number = 0) = ?2
             ORDER BY e.season_number, e.episode_number, e.id, f.id"
        ))?;
        let mut rows = stmt.query(params![show_id, season == 0])?;
        let mut episodes: Vec<PlaylistEpisode> = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get::<_, i64>(0)? as u64;
            if episodes.last().is_none_or(|last| last.episode_id != id) {
                episodes.push(PlaylistEpisode {
                    episode_id: id,
                    season_number: row.get::<_, i64>(1)?.max(0) as u32,
                    episode_number: row.get::<_, i64>(2)?.max(0) as u32,
                    title: row.get(3)?,
                    files: Vec::new(),
                });
            }
            if let Some(episode) = episodes.last_mut() {
                episode.files.push(file_from_row(row, 4)?);
            }
        }
        let mut places = HashMap::with_capacity(episodes.len());
        let mut holds: HashMap<u64, usize> = HashMap::new();
        for (index, episode) in episodes.iter().enumerate() {
            places.insert(episode.episode_id, index);
            for file in &episode.files {
                *holds.entry(file.file_id).or_default() += 1;
            }
        }
        Ok(Some(PlaylistShow {
            show_id: show_id as u64,
            title,
            episodes,
            places,
            holds,
        }))
    }

    /// A movie with the files that play it. `None` when there is no such movie.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn playlist_movie(&self, movie_id: u64) -> Result<Option<PlaylistMovie>, StorageError> {
        movie_on(&*self.read_conn()?, movie_id)
    }

    /// The other videos in a movie file's folder, ordered by name, each with
    /// the movie it belongs to when the library knows it as one.
    ///
    /// Empty when the folder holds episodes: it is a show's folder, not one of
    /// movies. Reads only the database.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn playlist_extras(
        &self,
        movie_id: u64,
        source_id: u64,
        folder: &str,
    ) -> Result<Vec<(PlaylistFile, Option<u64>)>, StorageError> {
        let conn = self.read_conn()?;
        let episodes: bool = conn.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM present_files f
                JOIN episode_files ef ON ef.file_id = f.id
                WHERE f.source_id = ?1 AND f.folder = ?2
             )",
            params![source_id as i64, folder],
            |row| row.get(0),
        )?;
        if episodes {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {FILE_COLUMNS},
                    (SELECT MIN(mf.movie_id) FROM movie_files mf WHERE mf.file_id = f.id)
                        AS other_movie
             FROM present_files f
             JOIN sources s ON s.id = f.source_id
             LEFT JOIN play_states ps ON ps.file_id = f.id
             WHERE f.source_id = ?1 AND f.folder = ?2
               AND NOT EXISTS (SELECT 1 FROM movie_files mf
                               WHERE mf.file_id = f.id AND mf.movie_id = ?3)"
        ))?;
        let mut files = stmt
            .query_map(
                params![source_id as i64, folder, movie_id as i64],
                |row| {
                    let other: Option<i64> = row.get("other_movie")?;
                    Ok((file_from_row(row, 0)?, other.map(|id| id as u64)))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        files.sort_by_cached_key(|(file, _)| crate::natural_sort_key(&file.path));
        Ok(files)
    }

    /// Current state of single files, for entries that are only a file. Files
    /// the database no longer holds are left out.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn playlist_files(
        &self,
        file_ids: &[u64],
    ) -> Result<HashMap<u64, PlaylistFile>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {FILE_COLUMNS}
             FROM files f
             JOIN sources s ON s.id = f.source_id
             LEFT JOIN play_states ps ON ps.file_id = f.id
             WHERE f.id = ?1"
        ))?;
        let mut found = HashMap::new();
        for &id in file_ids {
            let file = stmt
                .query_row(params![id as i64], |row| file_from_row(row, 0))
                .optional()?;
            if let Some(file) = file {
                found.insert(id, file);
            }
        }
        Ok(found)
    }

    /// Where playback of each file would resume. Ask only for files whose
    /// version set was played: each one is its own lookup.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn playlist_positions(&self, file_ids: &[u64]) -> Result<HashMap<u64, u64>, StorageError> {
        let conn = self.read_conn()?;
        let mut positions = HashMap::new();
        for &id in file_ids {
            if let Some(resume) = resume_position_on(&conn, id)? {
                positions.insert(id, resume.position_ms);
            }
        }
        Ok(positions)
    }

    /// The still of each episode and the backdrop of each movie that has one.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn playlist_art(
        &self,
        owners: &[MediaRef],
    ) -> Result<HashMap<MediaRef, ArtRef>, StorageError> {
        let targets: Vec<(MediaRef, ImageKind)> = owners
            .iter()
            .map(|owner| match owner {
                MediaRef::Episode(_) => (*owner, ImageKind::Still),
                _ => (*owner, ImageKind::Backdrop),
            })
            .collect();
        let conn = self.read_conn()?;
        Ok(crate::images::load_art_refs(&conn, &targets)?
            .into_iter()
            .map(|((owner, _), art)| (owner, art))
            .collect())
    }
}
