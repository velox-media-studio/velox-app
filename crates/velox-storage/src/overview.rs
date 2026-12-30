//! What the library page shows around the wall.

use crate::folders::{effective_rule_from_list, load_source_rules};
use crate::util::current_revision;
use crate::visibility::{MOVIE_VISIBLE_M, SHOW_VISIBLE_S};
use crate::{StorageError, VeloxDatabase};
use rusqlite::Connection;
use std::collections::{BTreeMap, HashMap};
use velox_model::library::{
    GenreCount, LibraryOverview, OfflineSource, UnrecognizedSummary, YearCount,
};

impl VeloxDatabase {
    /// Returns the counts per category, year and genre, what each offline
    /// source takes away, and what was scanned when nothing was recognized.
    /// Everything is read in one transaction.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_library_overview(&self) -> Result<LibraryOverview, StorageError> {
        let mut conn = self.read_conn()?;
        let tx = conn.transaction()?;
        let mut overview = LibraryOverview {
            has_sources: tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM sources WHERE removed_at_epoch_sec IS NULL)",
                [],
                |row| row.get(0),
            )?,
            all_count: 0,
            movie_count: 0,
            show_count: 0,
            animation_count: 0,
            years: Vec::new(),
            genres: Vec::new(),
            offline_sources: Vec::new(),
            unrecognized: None,
            revision: current_revision(&tx)?,
        };
        let movies = count_titles(&tx, &MOVIES, &mut overview)?;
        let shows = count_titles(&tx, &SHOWS, &mut overview)?;
        overview
            .years
            .sort_by_key(|entry| std::cmp::Reverse(entry.year));
        overview.genres = genre_counts(&tx, [(&MOVIES, &movies), (&SHOWS, &shows)])?;
        overview.offline_sources = offline_sources(&tx, [(&MOVIES, &movies), (&SHOWS, &shows)])?;
        if overview.has_sources && overview.all_count == 0 {
            overview.unrecognized = unrecognized(&tx)?;
        }
        tx.commit()?;
        Ok(overview)
    }
}

/// Where movies or shows are stored.
struct Kind {
    titles: &'static str,
    visible: &'static str,
    /// Selects something when a file of the title is on a reachable source.
    reachable: &'static str,
    files: &'static str,
    owner: &'static str,
    genres: &'static str,
    is_show: bool,
}

const MOVIES: Kind = Kind {
    titles: "movies m",
    visible: MOVIE_VISIBLE_M,
    reachable: "SELECT 1 FROM movie_files mf
        CROSS JOIN library_files lf ON lf.id = mf.file_id
        CROSS JOIN sources src ON src.id = lf.source_id
        WHERE mf.movie_id = m.id AND src.available != 0",
    files: "movie_files",
    owner: "movie_id",
    genres: "movie_genres",
    is_show: false,
};

const SHOWS: Kind = Kind {
    titles: "shows s",
    visible: SHOW_VISIBLE_S,
    reachable: "SELECT 1 FROM episode_files ef
        CROSS JOIN library_files lf ON lf.id = ef.file_id
        CROSS JOIN sources src ON src.id = lf.source_id
        WHERE ef.show_id = s.id AND src.available != 0",
    files: "episode_files",
    owner: "show_id",
    genres: "show_genres",
    is_show: true,
};

/// The titles that need more than counting, by id.
#[derive(Default)]
struct Exceptions {
    /// Not listed by the library: no file of them is left.
    hidden: Vec<i64>,
    /// Listed, with no file that can be played now.
    stranded: Vec<i64>,
}

/// Adds the listed titles of one kind to the category and year counts.
fn count_titles(
    conn: &Connection,
    kind: &Kind,
    overview: &mut LibraryOverview,
) -> Result<Exceptions, StorageError> {
    let Kind {
        titles,
        visible,
        reachable,
        ..
    } = kind;
    // A reachable title is visible, so most titles are decided by one look at
    // their files.
    let mut stmt = conn.prepare(&format!(
        "SELECT id, is_animation, year,
                CASE WHEN EXISTS ({reachable}) THEN 2 WHEN {visible} THEN 1 ELSE 0 END
         FROM {titles}"
    ))?;
    let mut rows = stmt.query([])?;
    let mut exceptions = Exceptions::default();
    let mut years: HashMap<u16, u64> = HashMap::new();
    while let Some(row) = rows.next()? {
        match row.get::<_, i64>(3)? {
            0 => {
                exceptions.hidden.push(row.get(0)?);
                continue;
            }
            1 => exceptions.stranded.push(row.get(0)?),
            _ => {}
        }
        overview.all_count += 1;
        if row.get::<_, bool>(1)? {
            overview.animation_count += 1;
        } else if kind.is_show {
            overview.show_count += 1;
        } else {
            overview.movie_count += 1;
        }
        let year = row
            .get::<_, Option<i64>>(2)?
            .and_then(|year| u16::try_from(year).ok());
        if let Some(year) = year {
            *years.entry(year).or_default() += 1;
        }
    }
    for (year, count) in years {
        match overview.years.iter_mut().find(|entry| entry.year == year) {
            Some(entry) => entry.count += count,
            None => overview.years.push(YearCount { year, count }),
        }
    }
    Ok(exceptions)
}

fn id_list(ids: &[i64]) -> String {
    ids.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// Titles per genre, the most common first. Spellings that differ only in
/// ASCII case are one genre, as they are for the genre filter.
fn genre_counts(
    conn: &Connection,
    kinds: [(&Kind, &Exceptions); 2],
) -> Result<Vec<GenreCount>, StorageError> {
    let mut genres: BTreeMap<String, GenreCount> = BTreeMap::new();
    for (kind, exceptions) in kinds {
        let Kind {
            genres: table,
            owner,
            ..
        } = kind;
        let hidden = id_list(&exceptions.hidden);
        let mut stmt = conn.prepare(&format!(
            "SELECT lower(genre), MIN(genre), COUNT(DISTINCT {owner}) FROM {table}
             WHERE {owner} NOT IN ({hidden}) GROUP BY lower(genre)"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let spelling: String = row.get(1)?;
            let count = row.get::<_, i64>(2)? as u64;
            let entry = genres.entry(row.get(0)?).or_insert_with(|| GenreCount {
                genre: spelling.clone(),
                count: 0,
            });
            entry.count += count;
            if spelling < entry.genre {
                entry.genre = spelling;
            }
        }
    }
    let mut genres: Vec<GenreCount> = genres.into_values().collect();
    // Stable, so equal counts stay in the order of their names.
    genres.sort_by_key(|genre| std::cmp::Reverse(genre.count));
    Ok(genres)
}

/// Every offline source with the number of titles that have a file on it and
/// none on a source that can be reached.
fn offline_sources(
    conn: &Connection,
    kinds: [(&Kind, &Exceptions); 2],
) -> Result<Vec<OfflineSource>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT id, name FROM sources
         WHERE removed_at_epoch_sec IS NULL AND available = 0
         ORDER BY sort_order, id",
    )?;
    let sources = stmt
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let mut affected: HashMap<i64, u64> = HashMap::new();
    for (kind, exceptions) in kinds {
        if exceptions.stranded.is_empty() {
            continue;
        }
        let Kind { files, owner, .. } = kind;
        let stranded = id_list(&exceptions.stranded);
        let mut stmt = conn.prepare(&format!(
            "SELECT lf.source_id, COUNT(DISTINCT own.{owner}) FROM {files} own
             CROSS JOIN library_files lf ON lf.id = own.file_id
             WHERE own.{owner} IN ({stranded})
             GROUP BY lf.source_id"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            *affected.entry(row.get(0)?).or_default() += row.get::<_, i64>(1)? as u64;
        }
    }
    Ok(sources
        .into_iter()
        .map(|(id, name)| OfflineSource {
            source_id: id as u64,
            name,
            affected_count: affected.get(&id).copied().unwrap_or(0),
        })
        .collect())
}

type ScannedSource = (u64, String, Vec<(String, u64)>);

/// The finished scan with the most videos, and the scanned folder of it that
/// holds most of them.
fn unrecognized(conn: &Connection) -> Result<Option<UnrecognizedSummary>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, lf.folder, COUNT(*) FROM sources s
         CROSS JOIN library_files lf ON lf.source_id = s.id
         WHERE s.removed_at_epoch_sec IS NULL AND s.last_scan_status = 'completed'
         GROUP BY s.sort_order, s.id, lf.folder",
    )?;
    let mut rows = stmt.query([])?;
    // (id, name, videos per folder) of each source, in the order of the list.
    let mut sources: Vec<ScannedSource> = Vec::new();
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)? as u64;
        if sources.last().is_none_or(|source| source.0 != id) {
            sources.push((id, row.get(1)?, Vec::new()));
        }
        if let Some(source) = sources.last_mut() {
            source.2.push((row.get(2)?, row.get::<_, i64>(3)? as u64));
        }
    }
    let total = |folders: &[(String, u64)]| folders.iter().map(|(_, n)| n).sum::<u64>();
    // Of equally large sources the first in the list, which `max_by_key` gives
    // when looking from the end.
    let Some((source_id, source_name, folders)) = sources
        .into_iter()
        .rev()
        .max_by_key(|(_, _, folders)| total(folders))
    else {
        return Ok(None);
    };
    let rules = load_source_rules(conn, source_id)?;
    let mut videos: BTreeMap<String, u64> = BTreeMap::new();
    for (folder, count) in folders {
        let scanned = effective_rule_from_list(&rules, &folder).path;
        *videos.entry(scanned).or_default() += count;
    }
    // The first of equally full folders, by path.
    let mut best: Option<(String, u64)> = None;
    for (folder, count) in videos {
        if best.as_ref().is_none_or(|(_, most)| count > *most) {
            best = Some((folder, count));
        }
    }
    Ok(best.map(|(folder, video_count)| UnrecognizedSummary {
        source_id,
        source_name,
        folder,
        video_count,
    }))
}
