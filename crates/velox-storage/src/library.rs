use crate::images::load_art_refs;
use crate::media::{load_movie, load_show};
use crate::search_index::SEP;
use crate::sort::{index_letter, sort_fields};
use crate::util::pinyin_typed;
use crate::util::{current_revision, hdr_str, invalid_column, search_query_text};
use crate::visibility::{show_state_cte, show_state_cte_for_ids, MOVIE_VISIBLE_M, SHOW_VISIBLE_S};
use crate::wall_filter::{excludes_movies, excludes_shows, push_title_conditions, ANY_HDR_FILE};
use crate::{StorageError, VeloxDatabase};
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use std::collections::{BTreeMap, HashMap, HashSet};
use velox_model::library::{
    is_in_progress, FacetCount, ImageKind, LibraryFacets, LibraryFilter, LibraryItem, LibraryPage,
    LibraryQuery, LibrarySort, MediaRef, MediaType, ResolutionBucket, SortDirection, SourceFacet,
    WATCHED_PERCENT,
};
use velox_model::library::{
    RESOLUTION_1080_MIN_LONG, RESOLUTION_1080_MIN_SHORT, RESOLUTION_1440_MIN_LONG,
    RESOLUTION_1440_MIN_SHORT, RESOLUTION_4K_MIN_LONG, RESOLUTION_4K_MIN_SHORT,
    RESOLUTION_720_MIN_LONG, RESOLUTION_720_MIN_SHORT,
};

const MOVIE_VISIBLE: &str = MOVIE_VISIBLE_M;
const SHOW_VISIBLE: &str = SHOW_VISIBLE_S;

fn resolution_bucket_index(bucket: ResolutionBucket) -> i32 {
    match bucket {
        ResolutionBucket::Sd => 0,
        ResolutionBucket::Hd720 => 1,
        ResolutionBucket::FullHd1080 => 2,
        ResolutionBucket::Qhd1440 => 3,
        ResolutionBucket::Uhd4k => 4,
    }
}

pub(crate) fn resolution_sql(width: &str, height: &str) -> String {
    format!(
        "(CASE
            WHEN {width} IS NULL OR {height} IS NULL OR {width} <= 0 OR {height} <= 0 THEN -1
            WHEN max({width}, {height}) >= {RESOLUTION_4K_MIN_LONG} OR min({width}, {height}) >= {RESOLUTION_4K_MIN_SHORT} THEN 4
            WHEN max({width}, {height}) >= {RESOLUTION_1440_MIN_LONG} OR min({width}, {height}) >= {RESOLUTION_1440_MIN_SHORT} THEN 3
            WHEN max({width}, {height}) >= {RESOLUTION_1080_MIN_LONG} OR min({width}, {height}) >= {RESOLUTION_1080_MIN_SHORT} THEN 2
            WHEN max({width}, {height}) >= {RESOLUTION_720_MIN_LONG} OR min({width}, {height}) >= {RESOLUTION_720_MIN_SHORT} THEN 1
            ELSE 0
         END)"
    )
}

fn hdr_sql(column: &str) -> String {
    format!(
        "(CASE {column}
            WHEN 'sdr' THEN 0
            WHEN 'hdr10' THEN 1
            WHEN 'hdr10_plus' THEN 2
            WHEN 'hlg' THEN 3
            WHEN 'dolby_vision' THEN 4
            ELSE -1
         END)"
    )
}

fn eligible_pinyin_query(normalized: &str) -> bool {
    normalized.len() >= 2 && normalized.bytes().all(|byte| byte.is_ascii_alphabetic())
}

fn keyword_condition(
    alias: &str,
    is_show: bool,
    keyword: &str,
    params: &mut Vec<Value>,
) -> Option<String> {
    if keyword.trim().is_empty() {
        return None;
    }
    let normalized = search_query_text(keyword);
    if normalized.is_empty() {
        return None;
    }
    let mut parts = vec![
        format!("instr({alias}.title_search, ?) > 0"),
        format!("instr({alias}.original_search, ?) > 0"),
    ];
    params.push(Value::Text(normalized.clone()));
    params.push(Value::Text(normalized.clone()));
    let typed = search_query_text(&pinyin_typed(keyword));
    if eligible_pinyin_query(&typed) {
        // The columns list every spelling; a match starts one of them.
        let needle = format!("{SEP}{typed}");
        for column in [
            "title_pinyin",
            "title_initials",
            "original_pinyin",
            "original_initials",
        ] {
            parts.push(format!("instr(char(31) || {alias}.{column}, ?) > 0"));
            params.push(Value::Text(needle.clone()));
        }
    }
    if is_show {
        parts.push(format!(
            "{alias}.id IN (
                SELECT c.media_id FROM credits c
                JOIN people p ON p.id = c.person_id
                WHERE c.media_type = 'show' AND instr(p.name_search, ?) > 0
            )"
        ));
        params.push(Value::Text(normalized.clone()));
        parts.push(format!(
            "{alias}.id IN (
                SELECT e.show_id FROM credits c
                JOIN episodes e ON e.id = c.media_id
                JOIN people p ON p.id = c.person_id
                WHERE c.media_type = 'episode' AND instr(p.name_search, ?) > 0
            )"
        ));
        params.push(Value::Text(normalized));
    } else {
        parts.push(format!(
            "{alias}.id IN (
                SELECT c.media_id FROM credits c
                JOIN people p ON p.id = c.person_id
                WHERE c.media_type = 'movie' AND instr(p.name_search, ?) > 0
            )"
        ));
        params.push(Value::Text(normalized));
    }
    Some(format!("({})", parts.join(" OR ")))
}

fn movie_branch(
    filter: &LibraryFilter,
    params: &mut Vec<Value>,
    need_progress: bool,
    now_epoch_sec: i64,
) -> (String, String) {
    let mut conditions = vec![MOVIE_VISIBLE.to_string()];
    let mut file_conditions: Vec<String> = Vec::new();
    let mut file_params: Vec<Value> = Vec::new();
    if let Some(source_id) = filter.source_id {
        file_conditions.push("lf.source_id = ?".to_string());
        file_params.push(Value::Integer(source_id as i64));
    }
    if let Some(bucket) = filter.resolution {
        file_conditions.push(format!("{} = ?", resolution_sql("lf.width", "lf.height")));
        file_params.push(Value::Integer(resolution_bucket_index(bucket) as i64));
    }
    if let Some(hdr) = filter.hdr_format {
        file_conditions.push("lf.hdr_format = ?".to_string());
        file_params.push(Value::Text(hdr_str(hdr).to_string()));
    }
    if filter.any_hdr {
        file_conditions.push(ANY_HDR_FILE.to_string());
    }
    if let Some(watched) = filter.watched {
        conditions.push("COALESCE(mp.watched, 0) = ?".to_string());
        params.push(Value::Integer(watched as i64));
    }
    if let Some(genre) = &filter.genre {
        conditions.push(
            "EXISTS (
                SELECT 1 FROM movie_genres mg
                WHERE mg.movie_id = m.id AND mg.genre = ? COLLATE NOCASE
            )"
            .to_string(),
        );
        params.push(Value::Text(genre.clone()));
    }
    if let Some(year_min) = filter.year_min {
        conditions.push("m.year IS NOT NULL AND m.year >= ?".to_string());
        params.push(Value::Integer(year_min as i64));
    }
    if let Some(year_max) = filter.year_max {
        conditions.push("m.year IS NOT NULL AND m.year <= ?".to_string());
        params.push(Value::Integer(year_max as i64));
    }
    if let Some(keyword) = &filter.keyword {
        if let Some(condition) = keyword_condition("m", false, keyword, params) {
            conditions.push(condition);
        }
    }
    push_title_conditions(filter, false, now_epoch_sec, &mut conditions, params);
    // Last, so the cheaper conditions are checked before any file is read.
    if !file_conditions.is_empty() {
        // A file that fits makes the title visible, so the first condition,
        // which looks for any file, is not needed.
        conditions.remove(0);
        conditions.push(format!(
            "EXISTS (
                SELECT 1 FROM movie_files mf
                CROSS JOIN library_files lf ON lf.id = mf.file_id
                WHERE mf.movie_id = m.id AND {}
            )",
            file_conditions.join(" AND ")
        ));
        params.append(&mut file_params);
    }
    let from_where = if need_progress {
        format!(
            "FROM movies m
             LEFT JOIN movie_progress mp ON mp.movie_id = m.id
             WHERE {}",
            conditions.join(" AND ")
        )
    } else {
        format!("FROM movies m WHERE {}", conditions.join(" AND "))
    };
    let select = if need_progress {
        format!(
            "SELECT 'movie' AS media_type, m.id AS id, m.title AS title,
                m.original_title AS original_title, m.year AS year, m.overview AS overview,
                m.rating AS rating, m.added_at_epoch_sec AS added_at,
                COALESCE(mp.watched, 0) AS watched,
                mp.last_played_at_epoch_sec AS last_played, m.sort_key AS sort_key
             {from_where}"
        )
    } else {
        format!(
            "SELECT 'movie' AS media_type, m.id AS id, m.title AS title,
                m.original_title AS original_title, m.year AS year, m.overview AS overview,
                m.rating AS rating, m.added_at_epoch_sec AS added_at,
                0 AS watched, NULL AS last_played, m.sort_key AS sort_key
             {from_where}"
        )
    };
    (select, from_where)
}

fn show_branch(
    filter: &LibraryFilter,
    params: &mut Vec<Value>,
    need_progress: bool,
    now_epoch_sec: i64,
) -> (String, String) {
    let mut conditions = vec![SHOW_VISIBLE.to_string()];
    let mut file_conditions: Vec<String> = Vec::new();
    let mut file_params: Vec<Value> = Vec::new();
    if let Some(source_id) = filter.source_id {
        file_conditions.push("lf.source_id = ?".to_string());
        file_params.push(Value::Integer(source_id as i64));
    }
    if let Some(bucket) = filter.resolution {
        file_conditions.push(format!("{} = ?", resolution_sql("lf.width", "lf.height")));
        file_params.push(Value::Integer(resolution_bucket_index(bucket) as i64));
    }
    if let Some(hdr) = filter.hdr_format {
        file_conditions.push("lf.hdr_format = ?".to_string());
        file_params.push(Value::Text(hdr_str(hdr).to_string()));
    }
    if filter.any_hdr {
        file_conditions.push(ANY_HDR_FILE.to_string());
    }
    if let Some(watched) = filter.watched {
        conditions.push("COALESCE(sp.watched, 0) = ?".to_string());
        params.push(Value::Integer(watched as i64));
    }
    if let Some(genre) = &filter.genre {
        conditions.push(
            "EXISTS (
                SELECT 1 FROM show_genres sg
                WHERE sg.show_id = s.id AND sg.genre = ? COLLATE NOCASE
            )"
            .to_string(),
        );
        params.push(Value::Text(genre.clone()));
    }
    if let Some(year_min) = filter.year_min {
        conditions.push("s.year IS NOT NULL AND s.year >= ?".to_string());
        params.push(Value::Integer(year_min as i64));
    }
    if let Some(year_max) = filter.year_max {
        conditions.push("s.year IS NOT NULL AND s.year <= ?".to_string());
        params.push(Value::Integer(year_max as i64));
    }
    if let Some(keyword) = &filter.keyword {
        if let Some(condition) = keyword_condition("s", true, keyword, params) {
            conditions.push(condition);
        }
    }
    push_title_conditions(filter, true, now_epoch_sec, &mut conditions, params);
    // Last, so the cheaper conditions are checked before any file is read.
    if !file_conditions.is_empty() {
        // A file that fits makes the title visible, so the first condition,
        // which looks for any file, is not needed.
        conditions.remove(0);
        conditions.push(format!(
            "EXISTS (
                SELECT 1 FROM episode_files ef
                CROSS JOIN library_files lf ON lf.id = ef.file_id
                WHERE ef.show_id = s.id AND {}
            )",
            file_conditions.join(" AND ")
        ));
        params.append(&mut file_params);
    }
    let from_where = if need_progress {
        format!(
            "FROM shows s
             LEFT JOIN show_state sp ON sp.show_id = s.id
             WHERE {}",
            conditions.join(" AND ")
        )
    } else {
        format!("FROM shows s WHERE {}", conditions.join(" AND "))
    };
    let select = if need_progress {
        format!(
            "SELECT 'show' AS media_type, s.id AS id, s.title AS title,
                s.original_title AS original_title, s.year AS year, s.overview AS overview,
                s.rating AS rating, s.added_at_epoch_sec AS added_at,
                COALESCE(sp.watched, 0) AS watched,
                sp.last_played_at_epoch_sec AS last_played, s.sort_key AS sort_key
             {from_where}"
        )
    } else {
        format!(
            "SELECT 'show' AS media_type, s.id AS id, s.title AS title,
                s.original_title AS original_title, s.year AS year, s.overview AS overview,
                s.rating AS rating, s.added_at_epoch_sec AS added_at,
                0 AS watched, NULL AS last_played, s.sort_key AS sort_key
             {from_where}"
        )
    };
    (select, from_where)
}

fn movie_progress_cte() -> String {
    format!(
        r#"movie_progress AS MATERIALIZED (
    SELECT movie_id, file_id, position_ms, duration_ms,
           movie_watched AS watched, last_played_at_epoch_sec, updated_at_epoch_sec
    FROM (
        SELECT
            mf.movie_id AS movie_id,
            ps.file_id AS file_id,
            ps.position_ms AS position_ms,
            ps.duration_ms AS duration_ms,
            MAX(CASE
                WHEN ps.watched != 0
                  OR (ps.duration_ms > 0
                      AND ps.position_ms * 100 >= ps.duration_ms * {WATCHED_PERCENT})
                THEN 1 ELSE 0
            END) OVER (PARTITION BY mf.movie_id) AS movie_watched,
            ps.last_played_at_epoch_sec AS last_played_at_epoch_sec,
            ps.updated_at_epoch_sec AS updated_at_epoch_sec,
            ROW_NUMBER() OVER (
                PARTITION BY mf.movie_id
                ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                         ps.last_played_at_epoch_sec DESC,
                         ps.updated_at_epoch_sec DESC,
                         ps.file_id DESC
            ) AS rn
        FROM play_states ps
        CROSS JOIN movie_files mf ON mf.file_id = ps.file_id
    )
    WHERE rn = 1
)"#
    )
}

fn progress_ctes(need_movie: bool, need_show: bool) -> String {
    let mut parts = Vec::new();
    if need_movie {
        parts.push(movie_progress_cte());
    }
    if need_show {
        parts.push(show_state_cte(None));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("WITH {}\n", parts.join(",\n"))
    }
}

/// Which of the movie and show branches a query needs. One is kept even when
/// the filters leave nothing, so that the statement stays valid; its condition
/// is then false.
fn included_branches(filter: &LibraryFilter) -> (bool, bool) {
    let include_show = !excludes_shows(filter);
    (!excludes_movies(filter) || !include_show, include_show)
}

fn build_library_branches(
    filter: &LibraryFilter,
    count_only: bool,
    need_progress: bool,
    now_epoch_sec: i64,
) -> (Vec<String>, Vec<Value>) {
    let mut params = Vec::new();
    let mut branches = Vec::new();
    let (include_movie, include_show) = included_branches(filter);
    if include_movie {
        let mut movie_params = Vec::new();
        let (select, from_where) =
            movie_branch(filter, &mut movie_params, need_progress, now_epoch_sec);
        params.extend(movie_params);
        if count_only {
            branches.push(format!("SELECT 1 {from_where}"));
        } else {
            branches.push(select);
        }
    }
    if include_show {
        let mut show_params = Vec::new();
        let (select, from_where) =
            show_branch(filter, &mut show_params, need_progress, now_epoch_sec);
        params.extend(show_params);
        if count_only {
            branches.push(format!("SELECT 1 {from_where}"));
        } else {
            branches.push(select);
        }
    }
    (branches, params)
}

/// The `WITH` clause, the rows that match `filter` and their parameters.
pub(crate) fn library_union(
    filter: &LibraryFilter,
    need_progress: bool,
    now_epoch_sec: i64,
) -> (String, String, Vec<Value>) {
    let (branches, params) = build_library_branches(filter, false, need_progress, now_epoch_sec);
    let (include_movie, include_show) = included_branches(filter);
    let with_clause = progress_ctes(
        need_progress && include_movie,
        need_progress && include_show,
    );
    (with_clause, branches.join(" UNION ALL "), params)
}

/// The order of the wall. It is total, so every query using it sees the same
/// sequence.
pub(crate) fn order_clause(sort: LibrarySort, direction: SortDirection) -> String {
    let sort_expr = match sort {
        LibrarySort::AddedAt => "added_at",
        LibrarySort::Title => "sort_key COLLATE NOCASE",
        LibrarySort::Year => "year",
        LibrarySort::Rating => "rating",
        LibrarySort::LastPlayed => "last_played",
    };
    let direction = match direction {
        SortDirection::Asc => "ASC",
        SortDirection::Desc => "DESC",
    };
    match sort {
        LibrarySort::Title => format!(
            "(CASE WHEN substr(sort_key, 1, 1) BETWEEN 'a' AND 'z' THEN 0 ELSE 1 END) ASC, sort_key COLLATE NOCASE {direction}, media_type ASC, id ASC"
        ),
        LibrarySort::Year | LibrarySort::Rating | LibrarySort::LastPlayed => format!(
            "(CASE WHEN {sort_expr} IS NULL THEN 1 ELSE 0 END) ASC, {sort_expr} {direction}, media_type ASC, id ASC"
        ),
        LibrarySort::AddedAt => format!("{sort_expr} {direction}, media_type ASC, id ASC"),
    }
}

#[cfg(test)]
pub(crate) fn build_library_page_query(query: &LibraryQuery) -> (String, Vec<Value>) {
    build_library_page_query_internal(query, false, crate::util::now_epoch_sec())
}

fn build_library_page_query_internal(
    query: &LibraryQuery,
    with_total: bool,
    now_epoch_sec: i64,
) -> (String, Vec<Value>) {
    let need_progress = query.filter.watched.is_some() || query.sort == LibrarySort::LastPlayed;
    let (with_clause, inner, mut params) =
        library_union(&query.filter, need_progress, now_epoch_sec);
    let order_clause = order_clause(query.sort, query.direction);
    let total_column = if with_total {
        ", COUNT(*) OVER () AS total_count"
    } else {
        ""
    };
    let sql = format!(
        "{with_clause}SELECT media_type, id, watched, last_played{total_column}
         FROM ({inner})
         ORDER BY {order_clause}
         LIMIT ? OFFSET ?"
    );
    params.push(Value::Integer(query.limit as i64));
    params.push(Value::Integer(query.offset as i64));
    (sql, params)
}

#[cfg(test)]
pub(crate) fn build_library_count_query(filter: &LibraryFilter) -> (String, Vec<Value>) {
    build_library_count_query_internal(filter, crate::util::now_epoch_sec())
}

fn build_library_count_query_internal(
    filter: &LibraryFilter,
    now_epoch_sec: i64,
) -> (String, Vec<Value>) {
    let need_progress = filter.watched.is_some();
    let (include_movie, include_show) = included_branches(filter);
    let (branches, params) = build_library_branches(filter, true, need_progress, now_epoch_sec);
    let with_clause = progress_ctes(
        need_progress && include_movie,
        need_progress && include_show,
    );
    (
        format!(
            "{with_clause}SELECT COUNT(*) FROM ({})",
            branches.join(" UNION ALL ")
        ),
        params,
    )
}

fn load_sort_key(
    conn: &Connection,
    table: &str,
    id: u64,
    fallback_title: &str,
) -> Result<String, StorageError> {
    let sql = format!("SELECT sort_key FROM {table} WHERE id = ?1");
    let stored: Option<String> = conn
        .query_row(&sql, params![id as i64], |row| row.get(0))
        .optional()?;
    Ok(match stored {
        Some(value) if !value.is_empty() => value,
        _ => sort_fields(fallback_title).sort_key,
    })
}

fn movie_item_from(
    conn: &Connection,
    id: u64,
    watched: bool,
    last_played: Option<i64>,
) -> Result<Option<LibraryItem>, StorageError> {
    let movie = match load_movie(conn, id)? {
        Some(movie) => movie,
        None => return Ok(None),
    };
    let available: bool = conn.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM movie_files mf
            CROSS JOIN library_files lf ON lf.id = mf.file_id
            CROSS JOIN sources src ON src.id = lf.source_id
            WHERE mf.movie_id = ?1 AND src.available != 0
        )",
        params![id as i64],
        |row| row.get::<_, i64>(0),
    )? != 0;
    let sort_key = load_sort_key(conn, "movies", id, &movie.sort_title)?;
    Ok(Some(LibraryItem {
        badges: Vec::new(),
        media_type: MediaType::Movie,
        id: movie.id,
        title: movie.title,
        original_title: movie.original_title,
        year: movie.year,
        overview: movie.overview,
        rating: movie.rating,
        genres: movie.genres,
        added_at_epoch_sec: movie.added_at_epoch_sec,
        watched,
        last_played_at_epoch_sec: last_played,
        available,
        index_letter: index_letter(&sort_key),
        poster: None,
        progress_percent: None,
        season_count: None,
        unwatched_episodes: None,
    }))
}

fn show_item_from(
    conn: &Connection,
    id: u64,
    watched: bool,
    last_played: Option<i64>,
) -> Result<Option<LibraryItem>, StorageError> {
    let show = match load_show(conn, id)? {
        Some(show) => show,
        None => return Ok(None),
    };
    let available: bool = conn.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM episodes e
            CROSS JOIN episode_files ef ON ef.episode_id = e.id
            CROSS JOIN library_files lf ON lf.id = ef.file_id
            CROSS JOIN sources src ON src.id = lf.source_id
            WHERE e.show_id = ?1 AND src.available != 0
        )",
        params![id as i64],
        |row| row.get::<_, i64>(0),
    )? != 0;
    let sort_key = load_sort_key(conn, "shows", id, &show.sort_title)?;
    Ok(Some(LibraryItem {
        badges: Vec::new(),
        media_type: MediaType::Show,
        id: show.id,
        title: show.title,
        original_title: show.original_title,
        year: show.year,
        overview: show.overview,
        rating: show.rating,
        genres: show.genres,
        added_at_epoch_sec: show.added_at_epoch_sec,
        watched,
        last_played_at_epoch_sec: last_played,
        available,
        index_letter: index_letter(&sort_key),
        poster: None,
        progress_percent: None,
        season_count: None,
        unwatched_episodes: None,
    }))
}

/// Loads multiple library items while deriving movie/show progress once in
/// bulk instead of materializing progress views per item.
pub(crate) fn load_library_items_by_ids(
    conn: &Connection,
    keys: &[(MediaType, u64)],
) -> Result<Vec<LibraryItem>, StorageError> {
    let movie_ids: Vec<u64> = keys
        .iter()
        .filter(|(kind, _)| *kind == MediaType::Movie)
        .map(|(_, id)| *id)
        .collect();
    let show_ids: Vec<u64> = keys
        .iter()
        .filter(|(kind, _)| *kind == MediaType::Show)
        .map(|(_, id)| *id)
        .collect();
    let movie_progress = movie_progress_for_ids(conn, &movie_ids)?;
    let mut show_progress: HashMap<u64, (bool, Option<i64>)> = HashMap::new();
    if !show_ids.is_empty() {
        let list = show_ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "WITH {} SELECT show_id, watched, last_played_at_epoch_sec
             FROM show_state WHERE show_id IN ({list})",
            show_state_cte_for_ids(&show_ids)
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            let show_id: i64 = row.get(0)?;
            Ok((show_id as u64, (row.get::<_, i64>(1)? != 0, row.get(2)?)))
        })?;
        for row in rows {
            let (show_id, progress) = row?;
            show_progress.insert(show_id, progress);
        }
    }
    let mut items = Vec::with_capacity(keys.len());
    for (media_type, id) in keys {
        let item = match media_type {
            MediaType::Movie => {
                let (watched, last_played) =
                    movie_progress.get(id).copied().unwrap_or((false, None));
                movie_item_from(conn, *id, watched, last_played)?
            }
            MediaType::Show => {
                let (watched, last_played) =
                    show_progress.get(id).copied().unwrap_or((false, None));
                show_item_from(conn, *id, watched, last_played)?
            }
        };
        if let Some(item) = item {
            items.push(item);
        }
    }
    populate_library_items(conn, &mut items)?;
    Ok(items)
}

fn percent_for(position_ms: u64, duration_ms: u64) -> Option<u8> {
    if duration_ms == 0 || !is_in_progress(position_ms, duration_ms) {
        return None;
    }
    let percent = (position_ms as u128)
        .saturating_mul(100)
        .checked_div(duration_ms as u128)?;
    Some(percent.min(100) as u8)
}

pub(crate) fn populate_library_items(
    conn: &Connection,
    items: &mut [LibraryItem],
) -> Result<(), StorageError> {
    if items.is_empty() {
        return Ok(());
    }
    let movie_ids: Vec<u64> = items
        .iter()
        .filter(|item| item.media_type == MediaType::Movie)
        .map(|item| item.id)
        .collect();
    let show_ids: Vec<u64> = items
        .iter()
        .filter(|item| item.media_type == MediaType::Show)
        .map(|item| item.id)
        .collect();
    let targets: Vec<(MediaRef, ImageKind)> = items
        .iter()
        .map(|item| match item.media_type {
            MediaType::Movie => (MediaRef::Movie(item.id), ImageKind::Poster),
            MediaType::Show => (MediaRef::Show(item.id), ImageKind::Poster),
        })
        .collect();
    let images = load_art_refs(conn, &targets)?;
    let mut movie_percent: HashMap<u64, Option<u8>> = HashMap::new();
    if !movie_ids.is_empty() {
        let list = movie_ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT mf.movie_id, ps.file_id, ps.position_ms, ps.duration_ms,
                    ps.watched, ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
             FROM movie_files mf
             JOIN play_states ps ON ps.file_id = mf.file_id
             WHERE mf.movie_id IN ({list})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, i64>(1)? as u64,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, i64>(3)?.max(0) as u64,
                row.get::<_, i64>(4)? != 0,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        struct Choice {
            position: u64,
            duration: u64,
            last_played: Option<i64>,
            updated: i64,
            file_id: u64,
            watched: bool,
        }
        let mut best: HashMap<u64, Choice> = HashMap::new();
        for row in rows {
            let (movie_id, file_id, position, duration, watched, last_played, updated) = row?;
            let key = (last_played, updated, file_id);
            let entry = best.entry(movie_id).or_insert(Choice {
                position,
                duration,
                last_played,
                updated,
                file_id,
                watched,
            });
            let existing_key = (entry.last_played, entry.updated, entry.file_id);
            let newer = match (key.0, existing_key.0) {
                (Some(left), Some(right)) if left != right => left > right,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                _ => match key.1.cmp(&existing_key.1) {
                    std::cmp::Ordering::Greater => true,
                    std::cmp::Ordering::Less => false,
                    std::cmp::Ordering::Equal => key.2 > existing_key.2,
                },
            };
            if newer {
                entry.position = position;
                entry.duration = duration;
                entry.last_played = last_played;
                entry.updated = updated;
                entry.file_id = file_id;
                entry.watched = watched;
            }
            let _ = entry.watched;
        }
        for (movie_id, choice) in best {
            movie_percent.insert(movie_id, percent_for(choice.position, choice.duration));
        }
    }
    let mut show_percent: HashMap<u64, Option<u8>> = HashMap::new();
    let mut show_stats: HashMap<u64, (u32, u32)> = HashMap::new();
    if !show_ids.is_empty() {
        let list = show_ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        // CROSS JOIN fixes the join order here and below: left to itself the
        // planner starts from every file in the library.
        let sql = format!(
            "SELECT e.show_id, e.id, e.season_number, e.episode_number,
                    ef.file_id, ps.position_ms, ps.duration_ms, ps.watched,
                    ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
             FROM episodes e
             CROSS JOIN episode_files ef ON ef.episode_id = e.id
             CROSS JOIN library_files lf ON lf.id = ef.file_id
             CROSS JOIN play_states ps ON ps.file_id = ef.file_id
             WHERE e.show_id IN ({list})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, i64>(1)? as u64,
                row.get::<_, i64>(2)?.max(0) as u32,
                row.get::<_, i64>(3)?.max(0) as u32,
                row.get::<_, i64>(4)? as u64,
                row.get::<_, i64>(5)?.max(0) as u64,
                row.get::<_, i64>(6)?.max(0) as u64,
                row.get::<_, i64>(7)? != 0,
                row.get::<_, Option<i64>>(8)?,
                row.get::<_, i64>(9)?,
            ))
        })?;
        struct ShowChoice {
            percent: Option<u8>,
            last_played: Option<i64>,
            updated: i64,
            season: u32,
            episode: u32,
            file_id: u64,
        }
        let mut best: HashMap<u64, ShowChoice> = HashMap::new();
        for row in rows {
            let (
                show_id,
                _episode_id,
                season,
                episode,
                file_id,
                position,
                duration,
                watched,
                last_played,
                updated,
            ) = row?;
            let _ = watched;
            let Some(percent) = percent_for(position, duration) else {
                continue;
            };
            let key = (last_played, updated, season, episode, file_id);
            let replace = match best.get(&show_id) {
                None => true,
                Some(entry) => {
                    let existing = (
                        entry.last_played,
                        entry.updated,
                        entry.season,
                        entry.episode,
                        entry.file_id,
                    );
                    key > existing
                }
            };
            if replace {
                best.insert(
                    show_id,
                    ShowChoice {
                        percent: Some(percent),
                        last_played,
                        updated,
                        season,
                        episode,
                        file_id,
                    },
                );
            }
        }
        for (show_id, choice) in best {
            show_percent.insert(show_id, choice.percent);
        }
        let stats_sql = format!(
            "SELECT e.show_id,
                    COUNT(DISTINCT CASE WHEN e.season_number != 0 THEN e.season_number END),
                    COUNT(DISTINCT CASE
                        WHEN e.season_number != 0
                         AND NOT EXISTS (
                             SELECT 1 FROM episode_files ef2
                             JOIN play_states ps ON ps.file_id = ef2.file_id
                             WHERE ef2.episode_id = e.id
                               AND (ps.watched != 0
                                    OR (ps.duration_ms > 0
                                        AND ps.position_ms * 100 >=
                                            ps.duration_ms * {WATCHED_PERCENT}))
                         )
                        THEN e.id END)
             FROM episodes e
             CROSS JOIN episode_files ef ON ef.episode_id = e.id
             CROSS JOIN library_files lf ON lf.id = ef.file_id
             WHERE e.show_id IN ({list})
             GROUP BY e.show_id"
        );
        let mut stmt = conn.prepare(&stats_sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, i64>(1)?.max(0) as u32,
                row.get::<_, i64>(2)?.max(0) as u32,
            ))
        })?;
        for row in rows {
            let (show_id, seasons, unwatched) = row?;
            show_stats.insert(show_id, (seasons, unwatched));
        }
    }
    for item in items.iter_mut() {
        let (owner, percent) = match item.media_type {
            MediaType::Movie => (
                MediaRef::Movie(item.id),
                movie_percent.get(&item.id).copied().flatten(),
            ),
            MediaType::Show => (
                MediaRef::Show(item.id),
                show_percent.get(&item.id).copied().flatten(),
            ),
        };
        item.poster = images.get(&(owner, ImageKind::Poster)).cloned();
        item.progress_percent = percent;
        if item.media_type == MediaType::Show {
            let (seasons, unwatched) = show_stats.get(&item.id).copied().unwrap_or((0, 0));
            item.season_count = Some(seasons);
            item.unwatched_episodes = Some(unwatched);
        }
    }
    Ok(())
}

fn movie_progress_for_ids(
    conn: &Connection,
    ids: &[u64],
) -> Result<HashMap<u64, (bool, Option<i64>)>, StorageError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let list = ids
        .iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT mf.movie_id, ps.file_id, ps.position_ms, ps.duration_ms, ps.watched,
                ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
         FROM movie_files mf
         CROSS JOIN play_states ps ON ps.file_id = mf.file_id
         WHERE mf.movie_id IN ({list})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)? as u64,
            row.get::<_, i64>(1)? as u64,
            row.get::<_, i64>(2)?.max(0) as u64,
            row.get::<_, i64>(3)?.max(0) as u64,
            row.get::<_, i64>(4)? != 0,
            row.get::<_, Option<i64>>(5)?,
            row.get::<_, i64>(6)?,
        ))
    })?;
    struct Best {
        last_played: Option<i64>,
        updated: i64,
        file_id: u64,
        watched: bool,
    }
    let mut best: HashMap<u64, Best> = HashMap::new();
    for row in rows {
        let (movie_id, file_id, position, duration, watched, last_played, updated) = row?;
        let effective_watched = watched
            || (duration > 0
                && position.saturating_mul(100) >= duration.saturating_mul(WATCHED_PERCENT));
        let entry = best.entry(movie_id).or_insert(Best {
            last_played,
            updated,
            file_id,
            watched: false,
        });
        let newer = match (last_played, entry.last_played) {
            (Some(left), Some(right)) if left != right => left > right,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            _ => match updated.cmp(&entry.updated) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => file_id > entry.file_id,
            },
        };
        if newer {
            entry.last_played = last_played;
            entry.updated = updated;
            entry.file_id = file_id;
        }
        entry.watched |= effective_watched;
    }
    Ok(best
        .into_iter()
        .map(|(id, best)| (id, (best.watched, best.last_played)))
        .collect())
}

impl VeloxDatabase {
    /// Returns one page of library items with a total count and library
    /// revision read in the same read transaction.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_library_page(&self, query: &LibraryQuery) -> Result<LibraryPage, StorageError> {
        self.get_library_page_at(query, crate::util::now_epoch_sec())
    }

    /// [`Self::get_library_page`] with an explicit current time, which the
    /// long-unwatched filter counts its days from.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_library_page_at(
        &self,
        query: &LibraryQuery,
        now_epoch_sec: i64,
    ) -> Result<LibraryPage, StorageError> {
        let mut conn = self.read_conn()?;
        let tx = conn.transaction()?;
        let revision = current_revision(&tx)?;
        let need_progress = query.filter.watched.is_some() || query.sort == LibrarySort::LastPlayed;
        let (page_sql, page_params) = build_library_page_query_internal(query, true, now_epoch_sec);
        let mut stmt = tx.prepare(&page_sql)?;
        let rows = stmt.query_map(params_from_iter(page_params.iter()), |row| {
            let media_type_raw: String = row.get(0)?;
            let media_type = match media_type_raw.as_str() {
                "movie" => MediaType::Movie,
                "show" => MediaType::Show,
                other => return Err(invalid_column(0, format!("unknown media type {other}"))),
            };
            let id: i64 = row.get(1)?;
            let watched: i64 = row.get(2)?;
            let last_played: Option<i64> = row.get(3)?;
            let total: i64 = row.get(4)?;
            Ok((media_type, id as u64, watched != 0, last_played, total))
        })?;
        let mut rows_data = Vec::new();
        for row in rows {
            rows_data.push(row?);
        }
        drop(stmt);
        let total = if let Some(first) = rows_data.first() {
            first.4
        } else {
            let (count_sql, count_params) =
                build_library_count_query_internal(&query.filter, now_epoch_sec);
            tx.query_row(&count_sql, params_from_iter(count_params.iter()), |row| {
                row.get(0)
            })?
        };
        let keys: Vec<(MediaType, u64, bool, Option<i64>)> = rows_data
            .into_iter()
            .map(|(kind, id, watched, last_played, _)| (kind, id, watched, last_played))
            .collect();
        let mut movie_progress: HashMap<u64, (bool, Option<i64>)> = HashMap::new();
        let mut show_progress: HashMap<u64, (bool, Option<i64>)> = HashMap::new();
        if need_progress {
            for (media_type, id, watched, last_played) in &keys {
                match media_type {
                    MediaType::Movie => {
                        movie_progress.insert(*id, (*watched, *last_played));
                    }
                    MediaType::Show => {
                        show_progress.insert(*id, (*watched, *last_played));
                    }
                }
            }
        } else {
            let movie_ids: Vec<u64> = keys
                .iter()
                .filter(|(kind, _, _, _)| *kind == MediaType::Movie)
                .map(|(_, id, _, _)| *id)
                .collect();
            movie_progress = movie_progress_for_ids(&tx, &movie_ids)?;
            let show_ids: Vec<u64> = keys
                .iter()
                .filter(|(kind, _, _, _)| *kind == MediaType::Show)
                .map(|(_, id, _, _)| *id)
                .collect();
            if !show_ids.is_empty() {
                let list = show_ids
                    .iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                let sql = format!(
                    "WITH {} SELECT show_id, watched, last_played_at_epoch_sec
                     FROM show_state WHERE show_id IN ({list})",
                    show_state_cte_for_ids(&show_ids)
                );
                let mut stmt = tx.prepare(&sql)?;
                let rows = stmt.query_map([], |row| {
                    let show_id: i64 = row.get(0)?;
                    Ok((show_id as u64, (row.get::<_, i64>(1)? != 0, row.get(2)?)))
                })?;
                for row in rows {
                    let (show_id, progress) = row?;
                    show_progress.insert(show_id, progress);
                }
            }
        }
        let mut items = Vec::with_capacity(keys.len());
        for (media_type, id, _, _) in keys {
            let item = match media_type {
                MediaType::Movie => {
                    let (watched, last_played) =
                        movie_progress.get(&id).copied().unwrap_or((false, None));
                    movie_item_from(&tx, id, watched, last_played)?
                }
                MediaType::Show => {
                    let (watched, last_played) =
                        show_progress.get(&id).copied().unwrap_or((false, None));
                    show_item_from(&tx, id, watched, last_played)?
                }
            };
            if let Some(item) = item {
                items.push(item);
            }
        }
        populate_library_items(&tx, &mut items)?;
        if query.poster_badges {
            crate::quality::add_poster_badges(&tx, &mut items)?;
        }
        tx.commit()?;
        Ok(LibraryPage {
            items,
            total: total.max(0) as u64,
            revision,
        })
    }

    /// Returns facet counts for every library filter dimension.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_library_facets(&self) -> Result<LibraryFacets, StorageError> {
        let mut conn = self.read_conn()?;
        let tx = conn.transaction()?;
        let max_movie_id: i64 =
            tx.query_row("SELECT COALESCE(MAX(id), 0) FROM movies", [], |row| {
                row.get(0)
            })?;
        let max_show_id: i64 =
            tx.query_row("SELECT COALESCE(MAX(id), 0) FROM shows", [], |row| {
                row.get(0)
            })?;
        let movie_len = (max_movie_id.max(0) as usize) + 1;
        let show_len = (max_show_id.max(0) as usize) + 1;
        let mut movie_visible = vec![false; movie_len];
        let mut show_visible = vec![false; show_len];
        let mut movie_res = vec![0_u8; movie_len];
        let mut movie_hdr = vec![0_u8; movie_len];
        let mut show_res = vec![0_u8; show_len];
        let mut show_hdr = vec![0_u8; show_len];
        let mut years: BTreeMap<i64, u64> = BTreeMap::new();
        let mut movie_source_pairs: Vec<(u64, u64)> = Vec::new();

        {
            let sql = format!(
                "SELECT mf.movie_id, lf.source_id,
                        {}, {}, m.year
                 FROM movie_files mf
                 CROSS JOIN library_files lf ON lf.id = mf.file_id
                 CROSS JOIN movies m ON m.id = mf.movie_id",
                resolution_sql("lf.width", "lf.height"),
                hdr_sql("lf.hdr_format"),
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })?;
            for row in rows {
                let (owner_id, source_id, bucket, hdr, year) = row?;
                if owner_id < 0 || source_id < 0 {
                    continue;
                }
                let index = owner_id as usize;
                if index >= movie_len {
                    continue;
                }
                if !movie_visible[index] {
                    if let Some(year) = year {
                        *years.entry(year).or_insert(0) += 1;
                    }
                }
                movie_visible[index] = true;
                movie_source_pairs.push((source_id as u64, owner_id as u64));
                if (0..5).contains(&bucket) {
                    movie_res[index] |= 1_u8 << bucket;
                }
                if (0..5).contains(&hdr) {
                    movie_hdr[index] |= 1_u8 << hdr;
                }
            }
        }

        let mut show_source_counts: HashMap<u64, u64> = HashMap::new();
        {
            let sql = format!(
                "SELECT ef.show_id, lf.source_id,
                    COALESCE(SUM(DISTINCT CASE WHEN {res} >= 0 THEN 1 << {res} ELSE 0 END), 0),
                    COALESCE(SUM(DISTINCT CASE WHEN {hdr} >= 0 THEN 1 << {hdr} ELSE 0 END), 0)
                 FROM episode_files ef
                 CROSS JOIN library_files lf ON lf.id = ef.file_id
                 GROUP BY ef.show_id, lf.source_id",
                res = resolution_sql("lf.width", "lf.height"),
                hdr = hdr_sql("lf.hdr_format"),
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?;
            for row in rows {
                let (owner_id, source_id, res_mask, hdr_mask) = row?;
                if owner_id < 0 || source_id < 0 {
                    continue;
                }
                let index = owner_id as usize;
                if index >= show_len {
                    continue;
                }
                show_visible[index] = true;
                *show_source_counts.entry(source_id as u64).or_insert(0) += 1;
                for bucket in 0..5_u8 {
                    if res_mask & (1_i64 << bucket) != 0 {
                        show_res[index] |= 1_u8 << bucket;
                    }
                }
                for hdr in 0..5_u8 {
                    if hdr_mask & (1_i64 << hdr) != 0 {
                        show_hdr[index] |= 1_u8 << hdr;
                    }
                }
            }
        }

        let mut watched_shows = 0_u64;
        {
            let sql = format!(
                "WITH {} SELECT s.id, s.year, COALESCE(sp.watched, 0)
                 FROM shows s
                 LEFT JOIN show_state sp ON sp.show_id = s.id",
                show_state_cte(None)
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (id, year, watched) = row?;
                if id < 0 || id as usize >= show_len || !show_visible[id as usize] {
                    continue;
                }
                if let Some(year) = year {
                    *years.entry(year).or_insert(0) += 1;
                }
                if watched != 0 {
                    watched_shows += 1;
                }
            }
        }

        let mut watched_movies = 0_u64;
        {
            let sql = format!(
                "SELECT DISTINCT mf.movie_id
                 FROM movie_files mf
                 JOIN play_states ps ON ps.file_id = mf.file_id
                 WHERE ps.watched != 0
                    OR (ps.duration_ms > 0
                        AND ps.position_ms * 100 >= ps.duration_ms * {WATCHED_PERCENT})"
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
            for row in rows {
                let id = row?;
                if id >= 0 && (id as usize) < movie_len && movie_visible[id as usize] {
                    watched_movies += 1;
                }
            }
        }

        let mut genre_counts: BTreeMap<String, (String, u64)> = BTreeMap::new();
        let mut seen_movie_genres: HashSet<(i64, String)> = HashSet::new();
        {
            let mut stmt = tx.prepare(
                "SELECT movie_id, genre FROM movie_genres ORDER BY genre COLLATE NOCASE, genre",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, genre) = row?;
                if id >= 0 && (id as usize) < movie_len && movie_visible[id as usize] {
                    let key = genre.to_lowercase();
                    if seen_movie_genres.insert((id, key.clone())) {
                        let entry = genre_counts
                            .entry(key)
                            .or_insert_with(|| (genre.clone(), 0));
                        entry.1 += 1;
                    }
                }
            }
        }
        let mut seen_show_genres: HashSet<(i64, String)> = HashSet::new();
        {
            let mut stmt = tx.prepare(
                "SELECT show_id, genre FROM show_genres ORDER BY genre COLLATE NOCASE, genre",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, genre) = row?;
                if id >= 0 && (id as usize) < show_len && show_visible[id as usize] {
                    let key = genre.to_lowercase();
                    if seen_show_genres.insert((id, key.clone())) {
                        let entry = genre_counts
                            .entry(key)
                            .or_insert_with(|| (genre.clone(), 0));
                        entry.1 += 1;
                    }
                }
            }
        }

        movie_source_pairs.sort_unstable();
        movie_source_pairs.dedup();
        let mut source_count_rows = show_source_counts;
        for (source_id, _) in &movie_source_pairs {
            *source_count_rows.entry(*source_id).or_insert(0) += 1;
        }
        let sources: Vec<SourceFacet> = {
            let mut stmt = tx.prepare(
                "SELECT id, name FROM sources
                 WHERE removed_at_epoch_sec IS NULL
                 ORDER BY sort_order ASC, id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                let id: i64 = row.get(0)?;
                Ok((id as u64, row.get(1)?))
            })?;
            let mut list = Vec::new();
            for row in rows {
                let (source_id, name): (u64, String) = row?;
                list.push(SourceFacet {
                    source_id,
                    name,
                    count: source_count_rows.get(&source_id).copied().unwrap_or(0),
                });
            }
            list
        };

        let movie_count = movie_visible.iter().filter(|seen| **seen).count() as u64;
        let show_count = show_visible.iter().filter(|seen| **seen).count() as u64;
        let types = vec![
            FacetCount {
                value: "movie".to_string(),
                count: movie_count,
            },
            FacetCount {
                value: "show".to_string(),
                count: show_count,
            },
        ];
        let total_watched = watched_movies + watched_shows;
        let total_items = movie_count + show_count;
        let watched = vec![
            FacetCount {
                value: "watched".to_string(),
                count: total_watched,
            },
            FacetCount {
                value: "unwatched".to_string(),
                count: total_items.saturating_sub(total_watched),
            },
        ];

        let genres: Vec<FacetCount> = genre_counts
            .into_values()
            .map(|(value, count)| FacetCount { value, count })
            .collect();

        let years: Vec<FacetCount> = years
            .into_iter()
            .map(|(year, count)| FacetCount {
                value: year.to_string(),
                count,
            })
            .collect();

        let mut resolution_counts = [0_u64; 5];
        let mut hdr_counts = [0_u64; 5];
        for index in 0..movie_len {
            if !movie_visible[index] {
                continue;
            }
            for (bucket, count) in resolution_counts.iter_mut().enumerate() {
                if movie_res[index] & (1_u8 << bucket) != 0 {
                    *count += 1;
                }
            }
            for (hdr, count) in hdr_counts.iter_mut().enumerate() {
                if movie_hdr[index] & (1_u8 << hdr) != 0 {
                    *count += 1;
                }
            }
        }
        for index in 0..show_len {
            if !show_visible[index] {
                continue;
            }
            for (bucket, count) in resolution_counts.iter_mut().enumerate() {
                if show_res[index] & (1_u8 << bucket) != 0 {
                    *count += 1;
                }
            }
            for (hdr, count) in hdr_counts.iter_mut().enumerate() {
                if show_hdr[index] & (1_u8 << hdr) != 0 {
                    *count += 1;
                }
            }
        }
        let resolution_names = [
            ResolutionBucket::Sd.as_str(),
            ResolutionBucket::Hd720.as_str(),
            ResolutionBucket::FullHd1080.as_str(),
            ResolutionBucket::Qhd1440.as_str(),
            ResolutionBucket::Uhd4k.as_str(),
        ];
        let resolutions: Vec<FacetCount> = resolution_names
            .iter()
            .enumerate()
            .filter_map(|(index, name)| {
                let count = resolution_counts[index];
                (count > 0).then(|| FacetCount {
                    value: (*name).to_string(),
                    count,
                })
            })
            .collect();
        let hdr_names = ["sdr", "hdr10", "hdr10_plus", "hlg", "dolby_vision"];
        let hdr_formats: Vec<FacetCount> = hdr_names
            .iter()
            .enumerate()
            .filter_map(|(index, name)| {
                let count = hdr_counts[index];
                (count > 0).then(|| FacetCount {
                    value: (*name).to_string(),
                    count,
                })
            })
            .collect();
        tx.commit()?;
        Ok(LibraryFacets {
            types,
            sources,
            watched,
            genres,
            years,
            resolutions,
            hdr_formats,
        })
    }
}
