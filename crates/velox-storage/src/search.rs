use crate::images::load_art_refs;
use crate::util::{invalid_column, search_query_text};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, params_from_iter};
use velox_model::library::{ImageKind, MediaRef, MediaType, Person, SearchHit, SearchResults};

fn eligible_pinyin_query(normalized: &str) -> bool {
    normalized.len() >= 2 && normalized.bytes().all(|byte| byte.is_ascii_alphabetic())
}

impl VeloxDatabase {
    /// Searches movie and show titles, original titles and person names.
    ///
    /// Matching ignores case, accents, full-width vs half-width forms and
    /// common punctuation. Queries of two CJK characters are supported.
    /// Pure-letter queries of at least two letters also match pinyin full
    /// prefixes and pinyin initials. Title matches always rank ahead of
    /// actor-only matches, and actor works cover every matching person rather
    /// than only the limited people list.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn search(&self, query: &str, limit: usize) -> Result<SearchResults, StorageError> {
        let normalized = search_query_text(query);
        if normalized.is_empty() || limit == 0 {
            return Ok(SearchResults {
                media: Vec::new(),
                people: Vec::new(),
            });
        }
        let conn = self.read_conn()?;
        let pinyin_prefix = if eligible_pinyin_query(&normalized) {
            normalized.clone()
        } else {
            "\u{0001}".to_string()
        };
        let limit_i64 = limit as i64;

        let mut people = Vec::new();
        {
            let people_sql = format!(
                "SELECT p.id, p.name, p.tmdb_id, p.imdb_id FROM people p
                 WHERE instr(p.name_search, ?1) > 0
                   AND EXISTS (
                       SELECT 1 FROM credits c
                       WHERE c.person_id = p.id AND (
                           (c.media_type = 'movie' AND EXISTS (
                               SELECT 1 FROM movies m
                               WHERE m.id = c.media_id AND {MOVIE_VISIBLE_M}
                           ))
                           OR (c.media_type = 'show' AND EXISTS (
                               SELECT 1 FROM shows s
                               WHERE s.id = c.media_id AND {SHOW_VISIBLE_S}
                           ))
                           OR (c.media_type = 'episode' AND EXISTS (
                               SELECT 1 FROM episodes e
                               WHERE e.id = c.media_id AND {EPISODE_VISIBLE_E}
                           ))
                       )
                   )
                 ORDER BY p.name COLLATE NOCASE ASC, p.id ASC LIMIT ?2",
                MOVIE_VISIBLE_M = crate::visibility::MOVIE_VISIBLE_M,
                SHOW_VISIBLE_S = crate::visibility::SHOW_VISIBLE_S,
                EPISODE_VISIBLE_E = crate::visibility::EPISODE_VISIBLE_E,
            );
            let mut stmt = conn.prepare(&people_sql)?;
            let rows = stmt.query_map(params![normalized, limit_i64], |row| {
                let id: i64 = row.get(0)?;
                let tmdb: Option<i64> = row.get(2)?;
                Ok(Person {
                    id: id as u64,
                    name: row.get(1)?,
                    tmdb_id: tmdb.map(|v| v.max(0) as u64),
                    imdb_id: row.get(3)?,
                    avatar: None,
                })
            })?;
            for row in rows {
                people.push(row?);
            }
        }

        let movie_person = "OR m.id IN (
            SELECT c.media_id FROM credits c
            JOIN people p ON p.id = c.person_id
            WHERE c.media_type = 'movie' AND instr(p.name_search, ?1) > 0
        )";
        let show_person = "OR s.id IN (
            SELECT c.media_id FROM credits c
            JOIN people p ON p.id = c.person_id
            WHERE c.media_type = 'show' AND instr(p.name_search, ?1) > 0
        )
        OR s.id IN (
            SELECT e.show_id FROM credits c
            JOIN episodes e ON e.id = c.media_id
            JOIN people p ON p.id = c.person_id
            WHERE c.media_type = 'episode' AND instr(p.name_search, ?1) > 0
        )";
        let movie_pinyin_match = "OR substr(m.title_pinyin, 1, length(?4)) = ?4
             OR substr(m.title_initials, 1, length(?4)) = ?4
             OR substr(m.original_pinyin, 1, length(?4)) = ?4
             OR substr(m.original_initials, 1, length(?4)) = ?4";
        let show_pinyin_match = "OR substr(s.title_pinyin, 1, length(?4)) = ?4
             OR substr(s.title_initials, 1, length(?4)) = ?4
             OR substr(s.original_pinyin, 1, length(?4)) = ?4
             OR substr(s.original_initials, 1, length(?4)) = ?4";
        let movie_rank = "CASE
                WHEN substr(m.title_search, 1, length(?2)) = ?2
                     OR substr(m.original_search, 1, length(?2)) = ?2
                     OR substr(m.title_pinyin, 1, length(?4)) = ?4
                     OR substr(m.title_initials, 1, length(?4)) = ?4
                     OR substr(m.original_pinyin, 1, length(?4)) = ?4
                     OR substr(m.original_initials, 1, length(?4)) = ?4 THEN 0
                WHEN instr(m.title_search, ?1) > 0 OR instr(m.original_search, ?1) > 0 THEN 1
                ELSE 2
             END";
        let show_rank = "CASE
                WHEN substr(s.title_search, 1, length(?2)) = ?2
                     OR substr(s.original_search, 1, length(?2)) = ?2
                     OR substr(s.title_pinyin, 1, length(?4)) = ?4
                     OR substr(s.title_initials, 1, length(?4)) = ?4
                     OR substr(s.original_pinyin, 1, length(?4)) = ?4
                     OR substr(s.original_initials, 1, length(?4)) = ?4 THEN 0
                WHEN instr(s.title_search, ?1) > 0 OR instr(s.original_search, ?1) > 0 THEN 1
                ELSE 2
             END";
        let sql = format!(
            "SELECT media_type, id, title, original_title, year, matched_person FROM (
                SELECT
                    'movie' AS media_type,
                    m.id AS id,
                    m.title AS title,
                    m.original_title AS original_title,
                    m.year AS year,
                    CASE
                        WHEN instr(m.title_search, ?1) > 0 OR instr(m.original_search, ?1) > 0
                             {movie_pinyin_any} THEN NULL
                        ELSE (
                            SELECT p.name FROM credits c
                            JOIN people p ON p.id = c.person_id
                            WHERE c.media_type = 'movie' AND c.media_id = m.id
                              AND instr(p.name_search, ?1) > 0
                            ORDER BY p.name COLLATE NOCASE ASC LIMIT 1
                        )
                    END AS matched_person,
                    {movie_rank} AS rank
                FROM movies m
                WHERE (
                    instr(m.title_search, ?1) > 0
                    OR instr(m.original_search, ?1) > 0
                    {movie_pinyin_match}
                    {movie_person}
                )
                AND {MOVIE_VISIBLE_M}
                UNION ALL
                SELECT
                    'show' AS media_type,
                    s.id AS id,
                    s.title AS title,
                    s.original_title AS original_title,
                    s.year AS year,
                    CASE
                        WHEN instr(s.title_search, ?1) > 0 OR instr(s.original_search, ?1) > 0
                             {show_pinyin_any} THEN NULL
                        ELSE (
                            SELECT p.name FROM (
                                SELECT c.person_id FROM credits c
                                WHERE c.media_type = 'show' AND c.media_id = s.id
                                UNION
                                SELECT c.person_id FROM credits c
                                JOIN episodes e ON e.id = c.media_id
                                WHERE c.media_type = 'episode' AND e.show_id = s.id
                            ) matched
                            JOIN people p ON p.id = matched.person_id
                            WHERE instr(p.name_search, ?1) > 0
                            ORDER BY p.name COLLATE NOCASE ASC LIMIT 1
                        )
                    END AS matched_person,
                    {show_rank} AS rank
                FROM shows s
                WHERE (
                    instr(s.title_search, ?1) > 0
                    OR instr(s.original_search, ?1) > 0
                    {show_pinyin_match}
                    {show_person}
                )
                AND {SHOW_VISIBLE_S}
            )
            ORDER BY rank ASC, title COLLATE NOCASE ASC, id ASC
            LIMIT ?3",
            MOVIE_VISIBLE_M = crate::visibility::MOVIE_VISIBLE_M,
            SHOW_VISIBLE_S = crate::visibility::SHOW_VISIBLE_S,
            movie_pinyin_any = "OR substr(m.title_pinyin, 1, length(?4)) = ?4 OR substr(m.title_initials, 1, length(?4)) = ?4 OR substr(m.original_pinyin, 1, length(?4)) = ?4 OR substr(m.original_initials, 1, length(?4)) = ?4",
            show_pinyin_any = "OR substr(s.title_pinyin, 1, length(?4)) = ?4 OR substr(s.title_initials, 1, length(?4)) = ?4 OR substr(s.original_pinyin, 1, length(?4)) = ?4 OR substr(s.original_initials, 1, length(?4)) = ?4",
        );
        let values = [
            rusqlite::types::Value::Text(normalized.clone()),
            rusqlite::types::Value::Text(normalized),
            rusqlite::types::Value::Integer(limit_i64),
            rusqlite::types::Value::Text(pinyin_prefix),
        ];
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |row| {
            let media_type_raw: String = row.get(0)?;
            let media_type = match media_type_raw.as_str() {
                "movie" => MediaType::Movie,
                "show" => MediaType::Show,
                other => return Err(invalid_column(0, format!("unknown media type {other}"))),
            };
            let id: i64 = row.get(1)?;
            let year: Option<i64> = row.get(4)?;
            Ok(SearchHit {
                media_type,
                id: id as u64,
                title: row.get(2)?,
                original_title: row.get(3)?,
                year: year.map(|v| v.max(0) as u16),
                matched_person: row.get(5)?,
                poster: None,
            })
        })?;
        let mut media = Vec::new();
        for row in rows {
            media.push(row?);
        }
        let mut targets: Vec<(MediaRef, ImageKind)> = media
            .iter()
            .map(|hit| match hit.media_type {
                MediaType::Movie => (MediaRef::Movie(hit.id), ImageKind::Poster),
                MediaType::Show => (MediaRef::Show(hit.id), ImageKind::Poster),
            })
            .collect();
        for person in &people {
            targets.push((MediaRef::Person(person.id), ImageKind::Avatar));
        }
        let art = load_art_refs(&conn, &targets)?;
        for hit in &mut media {
            let owner = match hit.media_type {
                MediaType::Movie => MediaRef::Movie(hit.id),
                MediaType::Show => MediaRef::Show(hit.id),
            };
            hit.poster = art.get(&(owner, ImageKind::Poster)).cloned();
        }
        for person in &mut people {
            person.avatar = art
                .get(&(MediaRef::Person(person.id), ImageKind::Avatar))
                .cloned();
        }
        Ok(SearchResults { media, people })
    }
}
