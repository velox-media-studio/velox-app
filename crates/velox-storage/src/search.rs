//! One query over folders, movies, shows, episodes, files and people.
//!
//! Each group is a scan of narrow key columns that keeps only its best rows.
//! Anything costly about a row, such as whether it is still visible, is asked
//! only when the row is good enough to be kept.

use crate::images::load_art_refs;
use crate::search_terms::{parse_episode_query, Terms, ACTOR, CONTAINS};
use crate::selection::{choose_file, load_episode_file_candidates};
use crate::util::{invalid_column, normalize_folder_path, path_within_folder};
use crate::{StorageError, VeloxDatabase};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{params, params_from_iter, Connection, ErrorCode, OptionalExtension};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use velox_model::library::{
    ImageKind, MediaRef, MediaType, SearchEpisode, SearchFile, SearchFileOwner, SearchGroup,
    SearchMedia, SearchPerson, SearchProgress, SearchQuery, SearchResults,
    IN_PROGRESS_MIN_POSITION_MS, WATCHED_PERCENT,
};

/// Above this many matching people, their works are checked one by one.
const ACTOR_SET_MAX: usize = 500;
const MAX_LIMIT: usize = 1000;
/// SQLite steps between looks at whether a newer query has arrived.
const STEPS_PER_CHECK: i32 = 1000;

const MOVIE_VISIBLE: &str = "SELECT EXISTS (
    SELECT 1 FROM movie_files mf CROSS JOIN library_files lf ON lf.id = mf.file_id
    WHERE mf.movie_id = ?1)";
const SHOW_VISIBLE: &str = "SELECT EXISTS (
    SELECT 1 FROM episode_files ef CROSS JOIN library_files lf ON lf.id = ef.file_id
    WHERE ef.show_id = ?1)";
const EPISODE_VISIBLE: &str = "SELECT EXISTS (
    SELECT 1 FROM episode_files ef CROSS JOIN library_files lf ON lf.id = ef.file_id
    WHERE ef.episode_id = ?1)";

/// The place of one query in the order they were asked.
#[derive(Debug, Clone, Copy)]
pub struct SearchTicket(u64);

/// A row kept by [`TopK`]; smaller is better.
struct Ranked<T> {
    head: [u32; 3],
    name: String,
    tail: [i64; 4],
    value: T,
}

impl<T> Ranked<T> {
    fn key(&self) -> ([u32; 3], &str, [i64; 4]) {
        (self.head, &self.name, self.tail)
    }
}

impl<T> PartialEq for Ranked<T> {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}
impl<T> Eq for Ranked<T> {}
impl<T> PartialOrd for Ranked<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<T> Ord for Ranked<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

/// The best `k` rows seen.
struct TopK<T> {
    k: usize,
    heap: BinaryHeap<Ranked<T>>,
}

impl<T> TopK<T> {
    fn new(k: usize) -> Self {
        Self {
            k,
            heap: BinaryHeap::new(),
        }
    }

    /// Whether a row with this key would be kept.
    fn wants(&self, head: [u32; 3], name: &str, tail: [i64; 4]) -> bool {
        self.heap.len() < self.k
            || self
                .heap
                .peek()
                .is_some_and(|worst| (head, name, tail) < worst.key())
    }

    fn push(&mut self, head: [u32; 3], name: &str, tail: [i64; 4], value: T) {
        self.heap.push(Ranked {
            head,
            name: name.to_string(),
            tail,
            value,
        });
        if self.heap.len() > self.k {
            self.heap.pop();
        }
    }

    /// True when no row of rank `rank` or worse can get in any more.
    fn closed_to(&self, rank: u32) -> bool {
        self.heap.len() >= self.k && self.heap.peek().is_some_and(|worst| worst.head[0] < rank)
    }

    fn into_sorted(self) -> Vec<([u32; 3], T)> {
        self.heap
            .into_sorted_vec()
            .into_iter()
            .map(|row| (row.head, row.value))
            .collect()
    }
}

/// The first `limit` of the kept rows, and whether there were more.
fn group<T>(mut items: Vec<T>, limit: usize) -> SearchGroup<T> {
    let has_more = items.len() > limit;
    items.truncate(limit);
    SearchGroup { items, has_more }
}

fn text_of<'r>(row: &'r rusqlite::Row<'_>, column: usize) -> rusqlite::Result<&'r str> {
    match row.get_ref(column)? {
        ValueRef::Text(bytes) => {
            std::str::from_utf8(bytes).map_err(|_| invalid_column(column, "text is not UTF-8"))
        }
        _ => Err(invalid_column(column, "text expected")),
    }
}

fn exists(conn: &Connection, sql: &str, id: i64) -> Result<bool, StorageError> {
    Ok(conn
        .prepare_cached(sql)?
        .query_row([id], |row| row.get(0))?)
}

fn id_set(conn: &Connection, sql: &str) -> Result<HashSet<i64>, StorageError> {
    let mut stmt = conn.prepare_cached(sql)?;
    let ids = stmt.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

fn chars(text: &str) -> u32 {
    text.chars().count() as u32
}

/// The visible movies and shows a person is credited in. A credit on an
/// episode counts its show.
fn works_of(conn: &Connection, person_id: i64) -> Result<Vec<(MediaType, i64)>, StorageError> {
    let mut stmt = conn.prepare_cached(
        "SELECT 0, c.media_id FROM credits c
         WHERE c.person_id = ?1 AND c.media_type = 'movie' AND EXISTS (
             SELECT 1 FROM movie_files mf CROSS JOIN library_files lf ON lf.id = mf.file_id
             WHERE mf.movie_id = c.media_id)
         UNION
         SELECT 1, c.media_id FROM credits c
         WHERE c.person_id = ?1 AND c.media_type = 'show' AND EXISTS (
             SELECT 1 FROM episode_files ef CROSS JOIN library_files lf ON lf.id = ef.file_id
             WHERE ef.show_id = c.media_id)
         UNION
         SELECT 1, e.show_id FROM credits c CROSS JOIN episodes e ON e.id = c.media_id
         WHERE c.person_id = ?1 AND c.media_type = 'episode' AND EXISTS (
             SELECT 1 FROM episode_files ef CROSS JOIN library_files lf ON lf.id = ef.file_id
             WHERE ef.episode_id = e.id)",
    )?;
    let rows = stmt.query_map([person_id], |row| {
        let media_type = if row.get::<_, i64>(0)? == 0 {
            MediaType::Movie
        } else {
            MediaType::Show
        };
        Ok((media_type, row.get(1)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn has_work(conn: &Connection, person_id: i64) -> Result<bool, StorageError> {
    exists(
        conn,
        "SELECT EXISTS (SELECT 1 FROM credits c WHERE c.person_id = ?1 AND (
            (c.media_type = 'movie' AND EXISTS (
                SELECT 1 FROM movie_files mf CROSS JOIN library_files lf ON lf.id = mf.file_id
                WHERE mf.movie_id = c.media_id))
            OR (c.media_type = 'show' AND EXISTS (
                SELECT 1 FROM episode_files ef CROSS JOIN library_files lf ON lf.id = ef.file_id
                WHERE ef.show_id = c.media_id))
            OR (c.media_type = 'episode' AND EXISTS (
                SELECT 1 FROM episode_files ef CROSS JOIN library_files lf ON lf.id = ef.file_id
                WHERE ef.episode_id = c.media_id))))",
        person_id,
    )
}

/// The first matching person credited in a movie or show.
fn actor_of(
    conn: &Connection,
    terms: &Terms,
    media_type: MediaType,
    id: i64,
) -> Result<Option<String>, StorageError> {
    let mut values = vec![Value::Integer(id)];
    let condition = terms.condition("p.search_text", None, None, &mut values);
    let credits = match media_type {
        MediaType::Movie => {
            "SELECT person_id FROM credits WHERE media_type = 'movie' AND media_id = ?1"
        }
        MediaType::Show => {
            "SELECT person_id FROM credits WHERE media_type = 'show' AND media_id = ?1
             UNION
             SELECT c.person_id FROM episodes e
             CROSS JOIN credits c ON c.media_type = 'episode' AND c.media_id = e.id
             WHERE e.show_id = ?1"
        }
    };
    // The first parameter is the media id, the rest follow in order.
    let sql = format!(
        "SELECT p.name FROM ({credits}) c CROSS JOIN people p ON p.id = c.person_id
         WHERE {condition} ORDER BY p.name COLLATE NOCASE, p.id LIMIT 1"
    );
    Ok(conn
        .prepare_cached(&sql)?
        .query_row(params_from_iter(values), |row| row.get(0))
        .optional()?)
}

/// What one query has worked out so far.
struct Search<'a> {
    conn: &'a Connection,
    latest: &'a AtomicU64,
    ticket: u64,
    limit: usize,
}

/// A movie or show that made it into the results.
struct MediaHit {
    media_type: MediaType,
    id: i64,
    rank: u32,
}

#[derive(Default)]
struct Matched {
    movies: HashSet<i64>,
    shows: HashSet<i64>,
    episodes: HashSet<i64>,
}

impl Search<'_> {
    /// Stops when a newer query has been asked.
    fn check(&self) -> Result<(), StorageError> {
        if self.latest.load(Ordering::SeqCst) != self.ticket {
            return Err(StorageError::Superseded);
        }
        Ok(())
    }

    fn people(&self, terms: &Terms) -> Result<(Vec<i64>, Vec<i64>), StorageError> {
        let mut values = Vec::new();
        let condition = terms.condition("search_text", None, None, &mut values);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, search_text, name FROM people WHERE {condition}"
        ))?;
        let mut rows = stmt.query(params_from_iter(values))?;
        let mut matched = Vec::new();
        let mut top = TopK::new(self.limit + 1);
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if matched.len() <= ACTOR_SET_MAX {
                matched.push(id);
            }
            let name = text_of(row, 2)?;
            let head = [terms.rank(text_of(row, 1)?, ""), 0, chars(name)];
            let tail = [id, 0, 0, 0];
            if top.wants(head, name, tail) && has_work(self.conn, id)? {
                top.push(head, name, tail, id);
            }
        }
        let shown = top.into_sorted().into_iter().map(|(_, id)| id).collect();
        Ok((matched, shown))
    }

    /// Ids of movies, shows and episodes with playback left unfinished.
    fn in_progress(&self) -> Result<Matched, StorageError> {
        let unfinished = format!(
            "ps.position_ms >= {IN_PROGRESS_MIN_POSITION_MS}
             AND (ps.duration_ms <= 0 OR ps.position_ms * 100 < ps.duration_ms * {WATCHED_PERCENT})"
        );
        let movies = id_set(
            self.conn,
            &format!(
                "SELECT mf.movie_id FROM play_states ps
                 CROSS JOIN movie_files mf ON mf.file_id = ps.file_id WHERE {unfinished}"
            ),
        )?;
        let episodes = id_set(
            self.conn,
            &format!(
                "SELECT ef.episode_id FROM play_states ps
                 CROSS JOIN episode_files ef ON ef.file_id = ps.file_id WHERE {unfinished}"
            ),
        )?;
        // A show is being watched once anything in it was played, until all of
        // it has been.
        let shows = id_set(
            self.conn,
            &format!(
                "WITH {} SELECT show_id FROM show_state WHERE watched = 0",
                crate::visibility::show_state_cte(None)
            ),
        )?;
        Ok(Matched {
            movies,
            shows,
            episodes,
        })
    }

    fn media(
        &self,
        terms: &Terms,
        playing: &Matched,
        people: &[i64],
        matched: &mut Matched,
    ) -> Result<Vec<MediaHit>, StorageError> {
        // One more than the group holds, and one for the best match.
        let mut top: TopK<(MediaType, i64)> = TopK::new(self.limit + 2);
        for (media_type, table, visible, playing, matched) in [
            (
                MediaType::Movie,
                "movies",
                MOVIE_VISIBLE,
                &playing.movies,
                &mut matched.movies,
            ),
            (
                MediaType::Show,
                "shows",
                SHOW_VISIBLE,
                &playing.shows,
                &mut matched.shows,
            ),
        ] {
            let mut values = Vec::new();
            let condition = terms.condition(
                "search_text",
                Some("search_pinyin"),
                Some("year"),
                &mut values,
            );
            let mut stmt = self.conn.prepare(&format!(
                "SELECT id, search_text, search_pinyin, title, sort_key FROM {table}
                 WHERE {condition}"
            ))?;
            let mut rows = stmt.query(params_from_iter(values))?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                matched.insert(id);
                let rank = terms.rank(text_of(row, 1)?, text_of(row, 2)?);
                let head = [
                    rank,
                    u32::from(!playing.contains(&id)),
                    chars(text_of(row, 3)?),
                ];
                let name = text_of(row, 4)?;
                let tail = [media_type as i64, id, 0, 0];
                if top.wants(head, name, tail) && exists(self.conn, visible, id)? {
                    top.push(head, name, tail, (media_type, id));
                }
            }
            self.check()?;
        }
        if !people.is_empty() && !top.closed_to(ACTOR) {
            self.actor_media(terms, playing, people, matched, &mut top)?;
        }
        Ok(top
            .into_sorted()
            .into_iter()
            .map(|(head, (media_type, id))| MediaHit {
                media_type,
                id,
                rank: head[0],
            })
            .collect())
    }

    /// Adds movies and shows no title matched but an actor did.
    fn actor_media(
        &self,
        terms: &Terms,
        playing: &Matched,
        people: &[i64],
        matched: &Matched,
        top: &mut TopK<(MediaType, i64)>,
    ) -> Result<(), StorageError> {
        // Few people: go from them to their works. Many: ask each movie and
        // show that could still get in.
        let few = people.len() <= ACTOR_SET_MAX;
        let mut works: HashSet<(i64, i64)> = HashSet::new();
        if few {
            for &person in people {
                self.check()?;
                for (media_type, id) in works_of(self.conn, person)? {
                    works.insert((media_type as i64, id));
                }
            }
        }
        for (media_type, table, visible, playing, titled) in [
            (
                MediaType::Movie,
                "movies",
                MOVIE_VISIBLE,
                &playing.movies,
                &matched.movies,
            ),
            (
                MediaType::Show,
                "shows",
                SHOW_VISIBLE,
                &playing.shows,
                &matched.shows,
            ),
        ] {
            let ids: Vec<i64> = if few {
                works
                    .iter()
                    .filter(|(kind, _)| *kind == media_type as i64)
                    .map(|(_, id)| *id)
                    .collect()
            } else {
                let mut stmt = self.conn.prepare(&format!("SELECT id FROM {table}"))?;
                let ids = stmt.query_map([], |row| row.get(0))?;
                ids.collect::<Result<_, _>>()?
            };
            let mut stmt = self.conn.prepare(&format!(
                "SELECT title, sort_key FROM {table} WHERE id = ?1"
            ))?;
            for id in ids {
                if titled.contains(&id) {
                    continue;
                }
                self.check()?;
                let mut rows = stmt.query([id])?;
                let Some(row) = rows.next()? else { continue };
                let head = [
                    ACTOR,
                    u32::from(!playing.contains(&id)),
                    chars(text_of(row, 0)?),
                ];
                let name = text_of(row, 1)?;
                let tail = [media_type as i64, id, 0, 0];
                if top.wants(head, name, tail)
                    && (few
                        || (actor_of(self.conn, terms, media_type, id)?.is_some()
                            && exists(self.conn, visible, id)?))
                {
                    top.push(head, name, tail, (media_type, id));
                }
            }
        }
        Ok(())
    }

    fn episodes(
        &self,
        text: &str,
        terms: &Terms,
        playing: &Matched,
        matched: &mut Matched,
    ) -> Result<Vec<i64>, StorageError> {
        let mut top: TopK<i64> = TopK::new(self.limit + 1);
        if let Some(query) = parse_episode_query(text) {
            self.numbered_episodes(&query, playing, matched, &mut top)?;
        }
        let mut values = Vec::new();
        let condition = terms.condition("search_text", Some("search_pinyin"), None, &mut values);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, search_text, search_pinyin, title, show_id, season_number,
                    episode_number
             FROM episodes WHERE search_text != '' AND {condition}"
        ))?;
        let mut rows = stmt.query(params_from_iter(values))?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            // Already taken by its number.
            if !matched.episodes.insert(id) {
                continue;
            }
            let name = text_of(row, 1)?;
            let head = [
                terms.rank(name, text_of(row, 2)?),
                u32::from(!playing.episodes.contains(&id)),
                chars(text_of(row, 3)?),
            ];
            let tail = [row.get(4)?, row.get(5)?, row.get(6)?, id];
            if top.wants(head, name, tail) && exists(self.conn, EPISODE_VISIBLE, id)? {
                top.push(head, name, tail, id);
            }
        }
        Ok(top.into_sorted().into_iter().map(|(_, id)| id).collect())
    }

    /// Episodes asked for by show name and number.
    fn numbered_episodes(
        &self,
        query: &crate::search_terms::EpisodeQuery,
        playing: &Matched,
        matched: &mut Matched,
        top: &mut TopK<i64>,
    ) -> Result<(), StorageError> {
        let Some(terms) = Terms::new(query.show_words.iter().map(String::as_str)) else {
            return Ok(());
        };
        let mut values = Vec::new();
        let condition = terms.condition(
            "search_text",
            Some("search_pinyin"),
            Some("year"),
            &mut values,
        );
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, search_text, search_pinyin, title, sort_key FROM shows WHERE {condition}"
        ))?;
        let mut shows: HashMap<i64, (u32, u32, String)> = HashMap::new();
        let mut rows = stmt.query(params_from_iter(values))?;
        while let Some(row) = rows.next()? {
            let rank = terms.rank(text_of(row, 1)?, text_of(row, 2)?);
            shows.insert(row.get(0)?, (rank, chars(text_of(row, 3)?), row.get(4)?));
        }
        if shows.is_empty() {
            return Ok(());
        }
        // The show is recognised, so none of its episode files is listed again,
        // such as episode 13 or 23 for a query that ends in "3".
        matched.shows.extend(shows.keys().copied());
        let mut stmt = self.conn.prepare(
            "SELECT id, show_id, season_number, episode_number FROM episodes
             WHERE (?1 IS NULL OR season_number = ?1) AND (?2 IS NULL OR episode_number = ?2)",
        )?;
        let mut rows = stmt.query(params![query.season, query.episode])?;
        while let Some(row) = rows.next()? {
            let show_id: i64 = row.get(1)?;
            let Some((rank, length, name)) = shows.get(&show_id) else {
                continue;
            };
            let id: i64 = row.get(0)?;
            matched.episodes.insert(id);
            let season: i64 = row.get(2)?;
            let head = [*rank, u32::from(!playing.episodes.contains(&id)), *length];
            // Specials after the numbered seasons.
            let season = if season == 0 { i64::MAX } else { season };
            let tail = [show_id, season, row.get(3)?, id];
            if top.wants(head, name, tail) && exists(self.conn, EPISODE_VISIBLE, id)? {
                top.push(head, name, tail, id);
            }
        }
        Ok(())
    }

    /// Files already shown above as a movie or episode. A show found by its
    /// title, or named beside an episode number, stands for the files of all its
    /// episodes.
    fn covered_files(
        &self,
        matched: &Matched,
        actor_hits: &[&MediaHit],
    ) -> Result<HashSet<i64>, StorageError> {
        let mut movies = matched.movies.clone();
        movies.extend(
            actor_hits
                .iter()
                .filter(|hit| hit.media_type == MediaType::Movie)
                .map(|hit| hit.id),
        );
        let mut covered = HashSet::new();
        if !movies.is_empty() {
            let mut stmt = self
                .conn
                .prepare("SELECT file_id, movie_id FROM movie_files")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                if movies.contains(&row.get(1)?) {
                    covered.insert(row.get(0)?);
                }
            }
            self.check()?;
        }
        if !matched.episodes.is_empty() || !matched.shows.is_empty() {
            let mut stmt = self
                .conn
                .prepare("SELECT file_id, episode_id, show_id FROM episode_files")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let show: Option<i64> = row.get(2)?;
                if matched.episodes.contains(&row.get(1)?)
                    || show.is_some_and(|show| matched.shows.contains(&show))
                {
                    covered.insert(row.get(0)?);
                }
            }
            self.check()?;
        }
        Ok(covered)
    }

    /// Entry ids of matching folders and files: inside the current folder, or
    /// everywhere else.
    fn files(
        &self,
        terms: &Terms,
        query: &SearchQuery,
        covered: &HashSet<i64>,
    ) -> Result<(Vec<i64>, Vec<i64>), StorageError> {
        let active = id_set(
            self.conn,
            "SELECT id FROM sources WHERE removed_at_epoch_sec IS NULL",
        )?;
        let missing = id_set(
            self.conn,
            "SELECT id FROM files WHERE missing_since_epoch_sec IS NOT NULL",
        )?;
        let outside = id_set(
            self.conn,
            "SELECT id FROM files WHERE in_library = 0 OR missing_since_epoch_sec IS NOT NULL",
        )?;
        let scope = match &query.scope {
            Some(scope) => Some((
                scope.source_id as i64,
                normalize_folder_path(&scope.folder)?,
            )),
            None => None,
        };
        let mut values = Vec::new();
        let condition = terms.condition("search_text", Some("search_pinyin"), None, &mut values);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, source_id, folder, name, is_dir, file_id, browsed, depth, sort_key,
                    search_text, search_pinyin
             FROM search_entries WHERE {condition}"
        ))?;
        let mut rows = stmt.query(params_from_iter(values))?;
        let mut here: TopK<i64> = TopK::new(self.limit + 1);
        let mut files: TopK<i64> = TopK::new(self.limit + 1);
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let source: i64 = row.get(1)?;
            if !active.contains(&source) {
                continue;
            }
            let folder = text_of(row, 2)?;
            let is_dir: bool = row.get(4)?;
            let file_id: Option<i64> = row.get(5)?;
            let browsed: bool = row.get(6)?;
            let depth: i64 = row.get(7)?;
            let sort_key = text_of(row, 8)?;
            let inside = scope.as_ref().is_some_and(|(wanted, under)| {
                source == *wanted && path_within_folder(folder, under)
            });
            let (top, head) = if inside {
                (&mut here, [0, depth as u32, 0])
            } else {
                // A movie or episode above already stands for this file.
                if file_id.is_some_and(|file| covered.contains(&file) && !outside.contains(&file)) {
                    continue;
                }
                let text = text_of(row, 9)?;
                let rank = terms.rank(text, text_of(row, 10)?);
                (&mut files, [rank, chars(text), 0])
            };
            let tail = [source, depth, id, 0];
            if !top.wants(head, sort_key, tail) {
                continue;
            }
            let present = match file_id {
                _ if is_dir => {
                    browsed || self.folder_has_files(source, folder, text_of(row, 3)?)?
                }
                Some(file) => !missing.contains(&file),
                None => browsed,
            };
            if present {
                top.push(head, sort_key, tail, id);
            }
        }
        let ids = |top: TopK<i64>| top.into_sorted().into_iter().map(|(_, id)| id).collect();
        Ok((ids(here), ids(files)))
    }

    fn folder_has_files(
        &self,
        source: i64,
        parent: &str,
        name: &str,
    ) -> Result<bool, StorageError> {
        let path = if parent.is_empty() {
            name.to_string()
        } else {
            format!("{parent}/{name}")
        };
        // '0' is the character after '/'. Two lookups, so that each can seek
        // in the folder index.
        Ok(self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM files INDEXED BY idx_files_folder
                     WHERE source_id = ?1 AND folder = ?2 AND missing_since_epoch_sec IS NULL)
                 OR EXISTS (SELECT 1 FROM files INDEXED BY idx_files_folder
                     WHERE source_id = ?1 AND folder >= ?3 AND folder < ?4
                       AND missing_since_epoch_sec IS NULL)",
            )?
            .query_row(
                params![source, path, format!("{path}/"), format!("{path}0")],
                |row| row.get(0),
            )?)
    }

    fn file(&self, entry_id: i64) -> Result<SearchFile, StorageError> {
        let (mut file, in_library) = self
            .conn
            .prepare_cached(
                "SELECT e.source_id, s.name, s.available, e.folder, e.name, e.is_dir,
                        f.id, COALESCE(f.size_bytes, e.size_bytes), COALESCE(f.in_library, 0),
                        CASE WHEN s.kind IN ('jellyfin', 'emby') THEN f.locator END
                 FROM search_entries e
                 CROSS JOIN sources s ON s.id = e.source_id
                 LEFT JOIN files f ON f.id = e.file_id
                 WHERE e.id = ?1",
            )?
            .query_row([entry_id], |row| {
                let mut folder: String = row.get(3)?;
                let name: String = row.get(4)?;
                let open_path: Option<String> = row.get(9)?;
                // Ids stay out of what is shown.
                if open_path.is_some() {
                    folder.clear();
                }
                Ok((
                    SearchFile {
                        source_id: row.get::<_, i64>(0)? as u64,
                        source_name: row.get(1)?,
                        available: row.get(2)?,
                        path: if folder.is_empty() {
                            name
                        } else {
                            format!("{folder}/{name}")
                        },
                        is_dir: row.get(5)?,
                        file_id: row.get::<_, Option<i64>>(6)?.map(|v| v as u64),
                        size_bytes: row.get::<_, i64>(7)?.max(0) as u64,
                        owner: None,
                        open_path,
                    },
                    row.get::<_, bool>(8)?,
                ))
            })?;
        if let Some(file_id) = file.file_id.filter(|_| in_library) {
            file.owner = self.owner(file_id as i64)?;
        }
        Ok(file)
    }

    fn owner(&self, file_id: i64) -> Result<Option<SearchFileOwner>, StorageError> {
        let movie = self
            .conn
            .prepare_cached(
                "SELECT m.id, m.title FROM movie_files mf
                 CROSS JOIN movies m ON m.id = mf.movie_id WHERE mf.file_id = ?1",
            )?
            .query_row([file_id], |row| {
                Ok(SearchFileOwner::Movie {
                    movie_id: row.get::<_, i64>(0)? as u64,
                    title: row.get(1)?,
                })
            })
            .optional()?;
        if movie.is_some() {
            return Ok(movie);
        }
        Ok(self
            .conn
            .prepare_cached(
                "SELECT e.id, s.id, s.title, e.season_number, e.episode_number, e.title
                 FROM episode_files ef
                 CROSS JOIN episodes e ON e.id = ef.episode_id
                 CROSS JOIN shows s ON s.id = e.show_id
                 WHERE ef.file_id = ?1
                 ORDER BY e.season_number, e.episode_number LIMIT 1",
            )?
            .query_row([file_id], |row| {
                Ok(SearchFileOwner::Episode {
                    episode_id: row.get::<_, i64>(0)? as u64,
                    show_id: row.get::<_, i64>(1)? as u64,
                    show_title: row.get(2)?,
                    season_number: row.get(3)?,
                    episode_number: row.get(4)?,
                    title: row.get(5)?,
                })
            })
            .optional()?)
    }

    fn episode(&self, episode_id: i64) -> Result<Option<SearchEpisode>, StorageError> {
        let candidates = load_episode_file_candidates(self.conn, episode_id as u64)?;
        let Some(chosen) = choose_file(&candidates) else {
            return Ok(None);
        };
        let watched = exists(
            self.conn,
            &format!(
                "SELECT EXISTS (SELECT 1 FROM episode_files ef
                 CROSS JOIN play_states ps ON ps.file_id = ef.file_id
                 WHERE ef.episode_id = ?1 AND (ps.watched != 0 OR (ps.duration_ms > 0
                       AND ps.position_ms * 100 >= ps.duration_ms * {WATCHED_PERCENT})))"
            ),
            episode_id,
        )?;
        let progress = latest_progress(self.conn, "episode_files", "episode_id", episode_id)?;
        let episode = self
            .conn
            .prepare_cached(
                "SELECT e.show_id, s.title, e.season_number, e.episode_number, e.title
                 FROM episodes e CROSS JOIN shows s ON s.id = e.show_id WHERE e.id = ?1",
            )?
            .query_row([episode_id], |row| {
                Ok(SearchEpisode {
                    episode_id: episode_id as u64,
                    show_id: row.get::<_, i64>(0)? as u64,
                    show_title: row.get(1)?,
                    season_number: row.get(2)?,
                    episode_number: row.get(3)?,
                    title: row.get(4)?,
                    still: None,
                    file_id: chosen.file_id,
                    progress,
                    watched,
                    available: chosen.available,
                })
            })?;
        Ok(Some(episode))
    }

    fn person(&self, person_id: i64) -> Result<SearchPerson, StorageError> {
        let work_count = works_of(self.conn, person_id)?.len() as u32;
        Ok(self
            .conn
            .prepare_cached("SELECT name FROM people WHERE id = ?1")?
            .query_row([person_id], |row| {
                Ok(SearchPerson {
                    id: person_id as u64,
                    name: row.get(0)?,
                    avatar: None,
                    work_count,
                })
            })?)
    }

    fn run(&self, query: &SearchQuery) -> Result<SearchResults, StorageError> {
        let words = query.text.split_whitespace();
        let Some(terms) = Terms::new(words) else {
            return Ok(SearchResults::default());
        };
        let (people_matched, people_shown) = self.people(&terms)?;
        self.check()?;
        let playing = self.in_progress()?;
        let mut matched = Matched::default();
        let mut hits = self.media(&terms, &playing, &people_matched, &mut matched)?;
        self.check()?;
        // The best match is a title match; an actor alone is not enough.
        let best = hits
            .first()
            .is_some_and(|hit| hit.rank <= CONTAINS)
            .then(|| hits.remove(0));
        let has_more = hits.len() > self.limit;
        hits.truncate(self.limit);

        let episode_ids = self.episodes(&query.text, &terms, &playing, &mut matched)?;
        self.check()?;
        let actor_hits: Vec<&MediaHit> = hits.iter().filter(|hit| hit.rank == ACTOR).collect();
        let covered = self.covered_files(&matched, &actor_hits)?;
        let (here_ids, file_ids) = self.files(&terms, query, &covered)?;
        self.check()?;

        let mut media_items = load_media(
            self.conn,
            &hits
                .iter()
                .chain(best.as_ref())
                .map(|hit| (hit.media_type, hit.id))
                .collect::<Vec<_>>(),
        )?;
        for (item, hit) in media_items.iter_mut().zip(hits.iter().chain(best.as_ref())) {
            self.check()?;
            if hit.rank == ACTOR {
                item.matched_person = actor_of(self.conn, &terms, hit.media_type, hit.id)?;
            }
        }
        let best = best.and_then(|_| media_items.pop());

        let mut episodes = Vec::new();
        for id in episode_ids {
            self.check()?;
            episodes.extend(self.episode(id)?);
        }
        let mut people = Vec::new();
        for id in people_shown {
            self.check()?;
            people.push(self.person(id)?);
        }
        let files = |ids: Vec<i64>| -> Result<Vec<SearchFile>, StorageError> {
            ids.into_iter()
                .map(|id| {
                    self.check()?;
                    self.file(id)
                })
                .collect()
        };
        let mut results = SearchResults {
            here: group(files(here_ids)?, self.limit),
            best,
            media: SearchGroup {
                items: media_items,
                has_more,
            },
            episodes: group(episodes, self.limit),
            files: group(files(file_ids)?, self.limit),
            people: group(people, self.limit),
        };

        let targets: Vec<(MediaRef, ImageKind)> = results
            .episodes
            .items
            .iter()
            .map(|e| (MediaRef::Episode(e.episode_id), ImageKind::Still))
            .chain(
                results
                    .people
                    .items
                    .iter()
                    .map(|p| (MediaRef::Person(p.id), ImageKind::Avatar)),
            )
            .collect();
        let art = load_art_refs(self.conn, &targets)?;
        for episode in &mut results.episodes.items {
            episode.still = art
                .get(&(MediaRef::Episode(episode.episode_id), ImageKind::Still))
                .cloned();
        }
        for person in &mut results.people.items {
            person.avatar = art
                .get(&(MediaRef::Person(person.id), ImageKind::Avatar))
                .cloned();
        }
        Ok(results)
    }
}

/// Position and length of the file of a movie or episode played last.
fn latest_progress(
    conn: &Connection,
    links: &str,
    column: &str,
    id: i64,
) -> Result<Option<SearchProgress>, StorageError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT ps.position_ms, ps.duration_ms FROM {links} l
             CROSS JOIN play_states ps ON ps.file_id = l.file_id
             WHERE l.{column} = ?1
             ORDER BY ps.last_played_at_epoch_sec IS NULL,
                      ps.last_played_at_epoch_sec DESC,
                      ps.updated_at_epoch_sec DESC, ps.file_id DESC
             LIMIT 1"
        ))?
        .query_row([id], |row| {
            Ok(SearchProgress {
                position_ms: row.get::<_, i64>(0)?.max(0) as u64,
                duration_ms: row.get::<_, i64>(1)?.max(0) as u64,
            })
        })
        .optional()?)
}

/// Loads what the screens show of each movie and show, in the given order.
fn load_media(
    conn: &Connection,
    keys: &[(MediaType, i64)],
) -> Result<Vec<SearchMedia>, StorageError> {
    let shows: Vec<u64> = keys
        .iter()
        .filter(|(media_type, _)| *media_type == MediaType::Show)
        .map(|(_, id)| *id as u64)
        .collect();
    let mut next_up = crate::home::load_show_next_ups(conn, &shows)?;
    let watched_shows: HashSet<i64> = id_set(
        conn,
        &format!(
            "WITH {} SELECT show_id FROM show_state WHERE watched != 0",
            crate::visibility::show_state_cte_for_ids(&shows)
        ),
    )?;
    let targets: Vec<(MediaRef, ImageKind)> = keys
        .iter()
        .map(|&(media_type, id)| (media_ref(media_type, id), ImageKind::Poster))
        .collect();
    let art = load_art_refs(conn, &targets)?;
    let mut items = Vec::with_capacity(keys.len());
    for &(media_type, id) in keys {
        let (table, genres, links, link_column) = match media_type {
            MediaType::Movie => ("movies", "movie_genres", "movie_files", "movie_id"),
            MediaType::Show => ("shows", "show_genres", "episode_files", "show_id"),
        };
        let owner = match media_type {
            MediaType::Movie => "movie_id",
            MediaType::Show => "show_id",
        };
        let genre_list: Vec<String> = conn
            .prepare_cached(&format!(
                "SELECT genre FROM {genres} WHERE {owner} = ?1
                 ORDER BY genre COLLATE NOCASE LIMIT 2"
            ))?
            .query_map([id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let available = exists(
            conn,
            &format!(
                "SELECT EXISTS (SELECT 1 FROM {links} l
                 CROSS JOIN library_files lf ON lf.id = l.file_id
                 CROSS JOIN sources s ON s.id = lf.source_id
                 WHERE l.{link_column} = ?1 AND s.available != 0)"
            ),
            id,
        )?;
        let (progress, watched, next_up) = match media_type {
            MediaType::Movie => (
                latest_progress(conn, "movie_files", "movie_id", id)?,
                exists(
                    conn,
                    &format!(
                        "SELECT EXISTS (SELECT 1 FROM movie_files mf
                         CROSS JOIN play_states ps ON ps.file_id = mf.file_id
                         WHERE mf.movie_id = ?1 AND (ps.watched != 0 OR (ps.duration_ms > 0
                               AND ps.position_ms * 100 >= ps.duration_ms * {WATCHED_PERCENT})))"
                    ),
                    id,
                )?,
                None,
            ),
            MediaType::Show => (
                None,
                watched_shows.contains(&id),
                next_up.remove(&(id as u64)),
            ),
        };
        let item = conn
            .prepare_cached(&format!(
                "SELECT title, original_title, year FROM {table} WHERE id = ?1"
            ))?
            .query_row([id], |row| {
                Ok(SearchMedia {
                    media_type,
                    id: id as u64,
                    title: row.get(0)?,
                    original_title: row.get(1)?,
                    year: row.get::<_, Option<i64>>(2)?.map(|v| v.max(0) as u16),
                    genres: genre_list,
                    poster: art
                        .get(&(media_ref(media_type, id), ImageKind::Poster))
                        .cloned(),
                    progress,
                    next_up,
                    watched,
                    available,
                    matched_person: None,
                })
            })?;
        items.push(item);
    }
    Ok(items)
}

fn media_ref(media_type: MediaType, id: i64) -> MediaRef {
    match media_type {
        MediaType::Movie => MediaRef::Movie(id as u64),
        MediaType::Show => MediaRef::Show(id as u64),
    }
}

/// Removes the interrupt check from a connection that is used again.
struct Interruptible<'a>(&'a mut Connection);

impl<'a> Interruptible<'a> {
    fn new(
        conn: &'a mut Connection,
        latest: Arc<AtomicU64>,
        ticket: u64,
    ) -> rusqlite::Result<Self> {
        conn.progress_handler(
            STEPS_PER_CHECK,
            Some(move || latest.load(Ordering::SeqCst) != ticket),
        )?;
        Ok(Self(conn))
    }
}

impl Drop for Interruptible<'_> {
    fn drop(&mut self) {
        // Removing a handler cannot fail on an open connection.
        let _ = self.0.progress_handler(0, None::<fn() -> bool>);
    }
}

impl VeloxDatabase {
    /// Takes the next place in line. Every query asked before is superseded
    /// from this moment and stops as soon as it notices.
    pub fn begin_search(&self) -> SearchTicket {
        SearchTicket(self.latest_search.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// Searches folders, movies, shows, episodes, video files and people.
    ///
    /// Every word, separated by spaces, has to match the same item. Matching
    /// ignores case, accents, full-width forms, punctuation and the difference
    /// between simplified and traditional characters; titles and names of files
    /// also match by the start of their pinyin or pinyin initials, and movies
    /// and shows by their year.
    ///
    /// Fails with [`StorageError::Superseded`] once a later ticket is taken.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn search(
        &self,
        ticket: SearchTicket,
        query: &SearchQuery,
    ) -> Result<SearchResults, StorageError> {
        let mut conn = self.search_conn()?;
        let interruptible = Interruptible::new(&mut conn, self.latest_search.clone(), ticket.0)?;
        let search = Search {
            conn: interruptible.0,
            latest: &self.latest_search,
            ticket: ticket.0,
            limit: query.limit.min(MAX_LIMIT),
        };
        search.check()?;
        if search.limit == 0 {
            return Ok(SearchResults::default());
        }
        match search.run(query) {
            Err(StorageError::Sql(rusqlite::Error::SqliteFailure(error, _)))
                if error.code == ErrorCode::OperationInterrupted =>
            {
                Err(StorageError::Superseded)
            }
            result => result,
        }
    }

    /// The visible movies and shows a person is credited in, newest first.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn person_works(&self, person_id: u64) -> Result<Vec<SearchMedia>, StorageError> {
        let conn = self.read_conn()?;
        let mut keys = Vec::new();
        for (media_type, id) in works_of(&conn, person_id as i64)? {
            let table = match media_type {
                MediaType::Movie => "movies",
                MediaType::Show => "shows",
            };
            let (year, sort_key): (Option<i64>, String) = conn
                .prepare_cached(&format!("SELECT year, sort_key FROM {table} WHERE id = ?1"))?
                .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
            keys.push((year, sort_key, media_type, id));
        }
        keys.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| (a.2 as i64, a.3).cmp(&(b.2 as i64, b.3)))
        });
        let keys: Vec<(MediaType, i64)> = keys.into_iter().map(|key| (key.2, key.3)).collect();
        load_media(&conn, &keys)
    }
}
