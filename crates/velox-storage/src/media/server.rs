//! Writes what a media server lists into the library.
//!
//! A server never overwrites better data. It fills empty fields, updates the
//! fields it wrote itself, and replaces what was only guessed from a file
//! name. `server_items` remembers what each source wrote and what was there
//! before, so removing the source can put it back.

use super::*;
use crate::links::set_movie_part_in_tx;
use crate::sources::{apply_probe_on, require_source, trim_scans};
use crate::util::image_kind_str;
use rusqlite::types::Value as SqlValue;
use rusqlite::Transaction;
use serde_json::{Map, Value};
use velox_model::library::{FileProbe, ImageKind};

/// Server images rank below every sidecar and keep this rank as their mark.
const SERVER_IMAGE_RANK: i64 = 1000;

/// An image the server holds for an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerImageRef {
    pub kind: ImageKind,
    /// Where the source reads it from.
    pub path: String,
    /// Changes when the image does.
    pub tag: String,
}

/// The server's playback state of one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerPlayed {
    pub position_ms: u64,
    pub watched: bool,
    pub last_played_at_epoch_sec: Option<i64>,
}

/// One playable version of a movie or an episode.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerFile {
    pub locator: String,
    /// The name shown instead of the locator, which is made of ids.
    pub display_name: String,
    pub size_bytes: u64,
    pub probe: FileProbe,
    pub played: Option<ServerPlayed>,
    /// The file's name on the server's disk, empty when it does not say.
    pub source_name: String,
}

/// What a page could not bring up to date by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServerPageReport {
    /// Episodes dropped because their series is not in the library.
    pub skipped_episodes: u64,
    /// Series that now belong to another entry, whose other episodes have to
    /// be listed again.
    pub moved_shows: u64,
}

/// One listed item. The images of the scrapes are ignored; `images` holds them.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerEntry {
    Movie {
        item_id: String,
        scrape: MovieScrape,
        images: Vec<ServerImageRef>,
        files: Vec<ServerFile>,
    },
    /// A series without an episode in the same page only updates an entry.
    Show {
        item_id: String,
        /// The folder its episodes' files are under.
        folder: String,
        scrape: ShowScrape,
        images: Vec<ServerImageRef>,
    },
    /// Applied to a season that has episodes, so list episodes first.
    Season {
        item_id: String,
        series_id: String,
        season_number: u32,
        title: Option<String>,
        overview: Option<String>,
        images: Vec<ServerImageRef>,
    },
    Episode {
        item_id: String,
        series_id: String,
        season_number: u32,
        /// More than one when the file holds several episodes.
        episode_numbers: Vec<u32>,
        scrape: EpisodeScrape,
        images: Vec<ServerImageRef>,
        files: Vec<ServerFile>,
    },
}

#[derive(Default)]
struct Record {
    prior: Map<String, Value>,
    written: Map<String, Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Movie,
    Show,
    Season,
    Episode,
}

impl Owner {
    fn name(self) -> &'static str {
        match self {
            Owner::Movie => "movie",
            Owner::Show => "show",
            Owner::Season => "season",
            Owner::Episode => "episode",
        }
    }

    fn table(self) -> &'static str {
        match self {
            Owner::Movie => "movies",
            Owner::Show => "shows",
            Owner::Season => "seasons",
            Owner::Episode => "episodes",
        }
    }

    fn columns(self) -> &'static [&'static str] {
        match self {
            Owner::Movie => &[
                "title",
                "original_title",
                "sort_title",
                "year",
                "overview",
                "runtime_ms",
                "rating",
                "tmdb_id",
                "imdb_id",
                "match_status",
            ],
            Owner::Show => &[
                "title",
                "original_title",
                "sort_title",
                "year",
                "overview",
                "rating",
                "tmdb_id",
                "imdb_id",
                "match_status",
            ],
            Owner::Season => &["title", "overview"],
            Owner::Episode => &[
                "title",
                "original_title",
                "overview",
                "runtime_ms",
                "rating",
                "tmdb_id",
                "match_status",
            ],
        }
    }

    /// Joins the files of one entry, `?1`, as `f`.
    fn files_join(self) -> &'static str {
        match self {
            Owner::Movie => "movie_files l JOIN files f ON f.id = l.file_id WHERE l.movie_id = ?1",
            Owner::Show => {
                "episodes e JOIN episode_files l ON l.episode_id = e.id
                 JOIN files f ON f.id = l.file_id WHERE e.show_id = ?1"
            }
            Owner::Season => {
                "episodes e JOIN episode_files l ON l.episode_id = e.id
                 JOIN files f ON f.id = l.file_id WHERE e.season_id = ?1"
            }
            Owner::Episode => {
                "episode_files l JOIN files f ON f.id = l.file_id WHERE l.episode_id = ?1"
            }
        }
    }
}

fn read_row(
    conn: &Connection,
    owner: Owner,
    id: u64,
) -> Result<Option<Map<String, Value>>, StorageError> {
    let sql = format!(
        "SELECT {} FROM {} WHERE id = ?1",
        owner.columns().join(", "),
        owner.table()
    );
    Ok(conn
        .query_row(&sql, params![id as i64], |row| {
            let mut map = Map::new();
            for (index, column) in owner.columns().iter().enumerate() {
                let value = match row.get::<_, SqlValue>(index)? {
                    SqlValue::Integer(v) => Value::from(v),
                    SqlValue::Real(v) => Value::from(v),
                    SqlValue::Text(v) => Value::from(v),
                    SqlValue::Null | SqlValue::Blob(_) => Value::Null,
                };
                map.insert((*column).to_string(), value);
            }
            Ok(map)
        })
        .optional()?)
}

fn sql_value(value: &Value) -> SqlValue {
    match value {
        Value::String(text) => SqlValue::Text(text.clone()),
        Value::Number(number) => number.as_i64().map_or_else(
            || SqlValue::Real(number.as_f64().unwrap_or_default()),
            SqlValue::Integer,
        ),
        _ => SqlValue::Null,
    }
}

fn set_columns(
    conn: &Connection,
    owner: Owner,
    id: u64,
    changes: &[(String, Value)],
) -> Result<(), StorageError> {
    for (column, value) in changes {
        // Column names come from `Owner::columns` only.
        if !owner.columns().contains(&column.as_str()) {
            continue;
        }
        let sql = format!("UPDATE {} SET {column} = ?1 WHERE id = ?2", owner.table());
        conn.execute(&sql, params![sql_value(value), id as i64])?;
    }
    let renamed = changes.iter().any(|(column, _)| column.ends_with("title"));
    if renamed && matches!(owner, Owner::Movie | Owner::Show) {
        refresh_title_keys(conn, owner, id)?;
    }
    Ok(())
}

fn refresh_title_keys(conn: &Connection, owner: Owner, id: u64) -> Result<(), StorageError> {
    let table = owner.table();
    let (title, original, sort_title): (String, Option<String>, String) = conn.query_row(
        &format!("SELECT title, original_title, sort_title FROM {table} WHERE id = ?1"),
        params![id as i64],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let original = original.unwrap_or_default();
    let title_pinyin = sort_fields(&title);
    let original_pinyin = sort_fields(&original);
    let original_search = if original.is_empty() {
        String::new()
    } else {
        title_search_text(&original)
    };
    conn.execute(
        &format!(
            "UPDATE {table} SET title_search = ?1, original_search = ?2, sort_key = ?3,
                title_pinyin = ?4, title_initials = ?5, original_pinyin = ?6,
                original_initials = ?7
             WHERE id = ?8"
        ),
        params![
            title_search_text(&title),
            original_search,
            sort_fields(&sort_title).sort_key,
            title_pinyin.pinyin_full,
            title_pinyin.pinyin_initials,
            original_pinyin.pinyin_full,
            original_pinyin.pinyin_initials,
            id as i64,
        ],
    )?;
    Ok(())
}

fn load_record(
    conn: &Connection,
    source_id: u64,
    item_id: &str,
    owner: Owner,
    id: u64,
) -> Result<Option<Record>, StorageError> {
    let found: Option<(String, String)> = conn
        .query_row(
            "SELECT prior, written FROM server_items
             WHERE source_id = ?1 AND item_id = ?2 AND owner_type = ?3 AND owner_id = ?4",
            params![source_id as i64, item_id, owner.name(), id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(found.map(|(prior, written)| Record {
        prior: serde_json::from_str(&prior).unwrap_or_default(),
        written: serde_json::from_str(&written).unwrap_or_default(),
    }))
}

fn save_record(
    conn: &Connection,
    source_id: u64,
    item_id: &str,
    owner: Owner,
    id: u64,
    record: Record,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO server_items (source_id, item_id, owner_type, owner_id, prior, written)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (source_id, item_id, owner_type, owner_id)
         DO UPDATE SET prior = excluded.prior, written = excluded.written",
        params![
            source_id as i64,
            item_id,
            owner.name(),
            id as i64,
            Value::Object(record.prior).to_string(),
            Value::Object(record.written).to_string(),
        ],
    )?;
    Ok(())
}

/// The entry an item was written to before.
fn known_entry(
    conn: &Connection,
    source_id: u64,
    item_id: &str,
    owner: Owner,
) -> Result<Option<u64>, StorageError> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT owner_id FROM server_items
             WHERE source_id = ?1 AND item_id = ?2 AND owner_type = ?3
             ORDER BY owner_id LIMIT 1",
            params![source_id as i64, item_id, owner.name()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.map(|id| id as u64))
}

/// Whether a local NFO file describes any file of the entry.
fn has_nfo(conn: &Connection, owner: Owner, id: u64) -> Result<bool, StorageError> {
    let sql = format!(
        "SELECT EXISTS (SELECT 1 FROM folder_attachments a JOIN (
             SELECT f.source_id AS source_id, f.folder AS folder FROM {}
         ) used ON used.source_id = a.source_id
             AND (used.folder = a.folder OR used.folder LIKE a.folder || '/%')
         WHERE a.kind = 'nfo')",
        owner.files_join()
    );
    Ok(conn.query_row(&sql, params![id as i64], |row| row.get(0))?)
}

fn is_blank(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(_) => false,
    }
}

fn text(value: Option<&str>) -> Value {
    non_empty(value).map_or(Value::Null, Value::from)
}

fn number(value: Option<u64>) -> Value {
    value.map_or(Value::Null, |v| Value::from(v as i64))
}

/// Equal, allowing for the last digit a number loses on its way through JSON.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            (a.as_f64().unwrap_or_default() - b.as_f64().unwrap_or_default()).abs() < 1e-6
        }
        _ => a == b,
    }
}

fn genre_table(owner: Owner) -> Option<(&'static str, &'static str)> {
    match owner {
        Owner::Movie => Some(("movie_genres", "movie_id")),
        Owner::Show => Some(("show_genres", "show_id")),
        Owner::Season | Owner::Episode => None,
    }
}

fn read_genres(conn: &Connection, owner: Owner, id: u64) -> Result<Value, StorageError> {
    let Some((table, column)) = genre_table(owner) else {
        return Ok(Value::Array(Vec::new()));
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT genre FROM {table} WHERE {column} = ?1 ORDER BY genre"
    ))?;
    let genres = stmt
        .query_map(params![id as i64], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Value::from(genres))
}

fn write_genres(
    conn: &Connection,
    owner: Owner,
    id: u64,
    genres: &[String],
) -> Result<(), StorageError> {
    match owner {
        Owner::Movie => replace_movie_genres(conn, id, genres),
        Owner::Show => replace_show_genres(conn, id, genres),
        Owner::Season | Owner::Episode => Ok(()),
    }
}

/// `[name, role, department, character, order]` of each credit.
fn read_credits(conn: &Connection, owner: Owner, id: u64) -> Result<Value, StorageError> {
    let mut stmt = conn.prepare_cached(
        "SELECT p.name, c.role, c.department, c.character_name, c.ordering
         FROM credits c JOIN people p ON p.id = c.person_id
         WHERE c.media_type = ?1 AND c.media_id = ?2
         ORDER BY c.ordering, p.name, c.role, c.character_name",
    )?;
    let credits = stmt
        .query_map(params![owner.name(), id as i64], |row| {
            Ok(Value::from(vec![
                Value::from(row.get::<_, String>(0)?),
                Value::from(row.get::<_, String>(1)?),
                Value::from(row.get::<_, String>(2)?),
                Value::from(row.get::<_, String>(3)?),
                Value::from(row.get::<_, i64>(4)?),
            ]))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Value::from(credits))
}

fn stored_credits(value: &Value) -> Vec<CreditInput> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|credit| CreditInput {
            name: text(&credit[0]),
            tmdb_id: None,
            role: text(&credit[1]),
            department: Some(text(&credit[2])),
            character: Some(text(&credit[3])),
            order: credit[4].as_i64().unwrap_or_default(),
        })
        .collect()
}

fn is_empty_list(value: &Value) -> bool {
    value.as_array().is_none_or(Vec::is_empty)
}

/// The ids an item carried when it was last written to an entry.
fn told(tmdb_id: Option<u64>, imdb_id: Option<&str>) -> Value {
    serde_json::json!({ "tmdb": number(tmdb_id), "imdb": text(imdb_id) })
}

/// Whether the server identifies the item as something else than before.
fn rematched(
    conn: &Connection,
    source_id: u64,
    item_id: &str,
    owner: Owner,
    id: u64,
    now: &Value,
) -> Result<bool, StorageError> {
    let Some(record) = load_record(conn, source_id, item_id, owner, id)? else {
        return Ok(false);
    };
    let Some(before) = record.written.get("told") else {
        return Ok(false);
    };
    Ok(["tmdb", "imdb"]
        .iter()
        .any(|key| !before[*key].is_null() && !now[*key].is_null() && before[*key] != now[*key]))
}

struct Incoming<'a> {
    /// The entry was made for this item, so all it says is the server's.
    created: bool,
    ids: Option<Value>,
    fields: Vec<(&'static str, Value)>,
    genres: &'a [String],
    people: &'a [CreditInput],
    images: &'a [ServerImageRef],
}

/// Writes an item's data into an entry, as far as it may.
fn merge_entry(
    conn: &Connection,
    source_id: u64,
    item_id: &str,
    owner: Owner,
    id: u64,
    incoming: Incoming<'_>,
    now: i64,
) -> Result<(), StorageError> {
    let Some(current) = read_row(conn, owner, id)? else {
        return Ok(());
    };
    let status = current.get("match_status").and_then(Value::as_str);
    let manual = status == Some("manual");
    let guess = !manual
        && is_blank(current.get("overview"))
        && is_blank(current.get("tmdb_id"))
        && is_blank(current.get("imdb_id"))
        && !server_wrote(conn, owner.name(), id)?
        && !has_nfo(conn, owner, id)?;
    let mut record = load_record(conn, source_id, item_id, owner, id)?.unwrap_or_default();
    let mut changes: Vec<(String, Value)> = Vec::new();
    let mut has_ids = false;
    for (column, value) in incoming.fields {
        if is_blank(Some(&value)) {
            continue;
        }
        has_ids |= matches!(column, "tmdb_id" | "imdb_id");
        let old = current.get(column).cloned().unwrap_or(Value::Null);
        if same_value(&old, &value) {
            if incoming.created {
                record.prior.entry(column).or_insert(old);
                record.written.insert(column.to_string(), value);
            }
            continue;
        }
        let ours = record
            .written
            .get(column)
            .is_some_and(|written| same_value(written, &old));
        if is_blank(Some(&old)) || (!manual && (ours || guess)) {
            record.prior.entry(column).or_insert(old);
            record.written.insert(column.to_string(), value.clone());
            changes.push((column.to_string(), value));
        }
    }
    if has_ids && status == Some("unmatched") {
        let auto = Value::from(match_status_str(MatchStatus::Auto));
        record
            .prior
            .entry("match_status")
            .or_insert(Value::from("unmatched"));
        record
            .written
            .insert("match_status".to_string(), auto.clone());
        changes.push(("match_status".to_string(), auto));
    }
    set_columns(conn, owner, id, &changes)?;

    // Lists are replaced only while they are as this server left them.
    let may_replace = |record: &Record, key: &str, current: &Value| {
        is_empty_list(current) || (!manual && (guess || record.written.get(key) == Some(current)))
    };
    if genre_table(owner).is_some() && !incoming.genres.is_empty() {
        let before = read_genres(conn, owner, id)?;
        if may_replace(&record, "genres", &before) {
            write_genres(conn, owner, id, incoming.genres)?;
            let after = read_genres(conn, owner, id)?;
            if after != before || incoming.created {
                record.prior.entry("genres").or_insert(before);
                record.written.insert("genres".to_string(), after);
            }
        }
    }
    if !incoming.people.is_empty() {
        let before = read_credits(conn, owner, id)?;
        if may_replace(&record, "credits", &before) {
            replace_credits_on(conn, owner.name(), id, incoming.people)?;
            let after = read_credits(conn, owner, id)?;
            if after != before || incoming.created {
                record.prior.entry("credits").or_insert(before);
                record.written.insert("credits".to_string(), after);
            }
        }
    }
    if let Some(ids) = incoming.ids {
        record.written.insert("told".to_string(), ids);
    }
    write_images(conn, source_id, owner, id, incoming.images, now)?;
    save_record(conn, source_id, item_id, owner, id, record)
}

fn write_images(
    conn: &Connection,
    source_id: u64,
    owner: Owner,
    id: u64,
    images: &[ServerImageRef],
    now: i64,
) -> Result<(), StorageError> {
    for kind in [ImageKind::Poster, ImageKind::Backdrop, ImageKind::Still] {
        let image = images.iter().find(|image| image.kind == kind);
        let kind = image_kind_str(kind);
        let key = params![owner.name(), id as i64, kind, source_id as i64];
        let existing: Option<(i64, Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT id, source_path, source_etag FROM images
                 WHERE owner_type = ?1 AND owner_id = ?2 AND kind = ?3 AND source_id = ?4",
                key,
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        match (existing, image) {
            (Some((row, path, tag)), Some(image)) => {
                if path.as_deref() != Some(&image.path) || tag.as_deref() != Some(&image.tag) {
                    conn.execute(
                        "UPDATE images SET source_path = ?1, source_etag = ?2, local_path = NULL,
                            width = NULL, height = NULL, size_bytes = 0, covers_width = NULL
                         WHERE id = ?3",
                        params![image.path, image.tag, row],
                    )?;
                }
            }
            (Some((row, _, _)), None) => {
                conn.execute("DELETE FROM images WHERE id = ?1", params![row])?;
            }
            (None, Some(image)) => {
                // The first server's picture stays.
                conn.execute(
                    "INSERT INTO images (
                        owner_type, owner_id, kind, size_bytes, last_used_at_epoch_sec,
                        created_at_epoch_sec, source_id, source_path, source_etag, sidecar_rank
                     )
                     SELECT ?1, ?2, ?3, 0, ?4, ?4, ?5, ?6, ?7, ?8
                     WHERE NOT EXISTS (
                        SELECT 1 FROM images WHERE owner_type = ?1 AND owner_id = ?2
                           AND kind = ?3 AND sidecar_rank >= ?8
                     )",
                    params![
                        owner.name(),
                        id as i64,
                        kind,
                        now,
                        source_id as i64,
                        image.path,
                        image.tag,
                        SERVER_IMAGE_RANK,
                    ],
                )?;
            }
            (None, None) => {}
        }
    }
    Ok(())
}

/// The files of an item as stored, split by who decides their link.
struct Written {
    /// Files the server may link.
    auto: Vec<u64>,
    /// A file the user linked by hand.
    manual: Option<u64>,
    /// Every file of the item.
    all: Vec<u64>,
}

fn write_files(
    tx: &Transaction<'_>,
    source_id: u64,
    files: &[ServerFile],
    now: i64,
) -> Result<Written, StorageError> {
    let rules = crate::folders::load_source_rules(tx, source_id)?;
    let mut written = Written {
        auto: Vec::new(),
        manual: None,
        all: Vec::new(),
    };
    for file in files {
        let folder = folder_of_locator(&file.locator);
        let included = crate::folders::effective_rule_for_path(&rules, folder).included;
        let (id, state): (i64, String) = tx.query_row(
            "INSERT INTO files (
                source_id, locator, folder, size_bytes, first_seen_at_epoch_sec,
                seen_in_scan, probed, in_library, display_name, server_file_name
             ) VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, ?6, ?7, ?8)
             ON CONFLICT (source_id, locator) DO UPDATE SET
                size_bytes = excluded.size_bytes, in_library = excluded.in_library,
                display_name = excluded.display_name, missing_since_epoch_sec = NULL,
                server_file_name = excluded.server_file_name,
                seen_in_scan = 1
             RETURNING id, match_state",
            params![
                source_id as i64,
                file.locator,
                folder,
                file.size_bytes as i64,
                now,
                included,
                file.display_name,
                file.source_name,
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let id = id as u64;
        apply_probe_on(tx, id, &file.probe)?;
        write_played(tx, id, file, now)?;
        written.all.push(id);
        match state.as_str() {
            "manual" => written.manual = Some(id),
            "ignored" => {}
            _ if included => written.auto.push(id),
            _ => {}
        }
    }
    Ok(written)
}

/// Takes over the server's state the first time a file is listed. What the
/// server says later is compared with this by the progress sync, so a second
/// listing must not replace it.
fn write_played(
    tx: &Transaction<'_>,
    file_id: u64,
    file: &ServerFile,
    now: i64,
) -> Result<(), StorageError> {
    let Some(played) = file.played else {
        return Ok(());
    };
    let (seen, dirty): (bool, i64) = tx
        .query_row(
            "SELECT seen, dirty FROM server_play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .unwrap_or((false, 0));
    if seen {
        return Ok(());
    }
    if played.watched || played.position_ms > 0 {
        let local: Option<Option<i64>> = tx
            .query_row(
                "SELECT last_played_at_epoch_sec FROM play_states WHERE file_id = ?1",
                params![file_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        let newer = match local {
            None | Some(None) => true,
            Some(Some(local)) => played
                .last_played_at_epoch_sec
                .is_some_and(|server| server > local),
        };
        if newer {
            tx.execute(
                "INSERT INTO play_states (
                    file_id, position_ms, duration_ms, watched,
                    last_played_at_epoch_sec, updated_at_epoch_sec
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (file_id) DO UPDATE SET
                    position_ms = excluded.position_ms, duration_ms = excluded.duration_ms,
                    watched = excluded.watched,
                    last_played_at_epoch_sec = excluded.last_played_at_epoch_sec,
                    updated_at_epoch_sec = excluded.updated_at_epoch_sec, from_device = NULL",
                params![
                    file_id as i64,
                    played.position_ms as i64,
                    file.probe.duration_ms.unwrap_or(0) as i64,
                    played.watched,
                    played.last_played_at_epoch_sec,
                    now,
                ],
            )?;
        }
    }
    tx.execute(
        "INSERT INTO server_play_states
            (file_id, position_ms, watched, last_played_at_epoch_sec, dirty, seen)
         VALUES (?1, ?2, ?3, ?4, ?5, 1)
         ON CONFLICT (file_id) DO UPDATE SET
            position_ms = excluded.position_ms, watched = excluded.watched,
            last_played_at_epoch_sec = excluded.last_played_at_epoch_sec,
            dirty = excluded.dirty, seen = 1",
        params![
            file_id as i64,
            played.position_ms as i64,
            played.watched,
            played.last_played_at_epoch_sec,
            dirty,
        ],
    )?;
    Ok(())
}

/// Whether server data describes the entry the user linked a file to.
fn describes(
    conn: &Connection,
    owner: Owner,
    id: u64,
    title: &str,
    tmdb_id: Option<u64>,
) -> Result<bool, StorageError> {
    let Some(row) = read_row(conn, owner, id)? else {
        return Ok(false);
    };
    let same_title = row
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|found| normalize_search(found) == normalize_search(title));
    let same_id = tmdb_id.is_some() && row.get("tmdb_id") == Some(&number(tmdb_id));
    Ok(same_title || same_id)
}

/// Whether an entry holds files other than an item's own.
fn holds_other_files(
    conn: &Connection,
    owner: Owner,
    id: u64,
    mine: &dyn Fn(u64, u64, &str) -> bool,
) -> Result<bool, StorageError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT f.id, f.source_id, f.locator FROM {}",
        owner.files_join()
    ))?;
    let mut rows = stmt.query(params![id as i64])?;
    while let Some(row) = rows.next()? {
        let (file, source): (i64, i64) = (row.get(0)?, row.get(1)?);
        if !mine(file as u64, source as u64, &row.get::<_, String>(2)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Every item belongs to one entry of its kind: takes back what it wrote to
/// any other.
fn settle(
    conn: &Connection,
    source_id: u64,
    item_id: &str,
    owner: Owner,
    keep: Option<u64>,
) -> Result<(), StorageError> {
    let others: Vec<(i64, String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT owner_id, prior, written FROM server_items
             WHERE source_id = ?1 AND item_id = ?2 AND owner_type = ?3 AND owner_id IS NOT ?4",
        )?;
        let rows = stmt
            .query_map(
                params![
                    source_id as i64,
                    item_id,
                    owner.name(),
                    keep.map(|id| id as i64)
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?
            .collect::<Result<_, _>>()?;
        rows
    };
    for (id, prior, written) in others {
        revert_entry(conn, owner, id as u64, &prior, &written)?;
        conn.execute(
            "DELETE FROM server_items
             WHERE source_id = ?1 AND item_id = ?2 AND owner_type = ?3 AND owner_id = ?4",
            params![source_id as i64, item_id, owner.name(), id],
        )?;
        // Pictures go with the last item of this source on the entry.
        conn.execute(
            "DELETE FROM images WHERE owner_type = ?1 AND owner_id = ?2 AND source_id = ?3
               AND NOT EXISTS (SELECT 1 FROM server_items
                   WHERE source_id = ?3 AND owner_type = ?1 AND owner_id = ?2)",
            params![owner.name(), id, source_id as i64],
        )?;
    }
    Ok(())
}

fn apply_movie(
    tx: &Transaction<'_>,
    source_id: u64,
    item_id: &str,
    scrape: &MovieScrape,
    images: &[ServerImageRef],
    files: &[ServerFile],
    now: i64,
) -> Result<(), StorageError> {
    let written = write_files(tx, source_id, files, now)?;
    let ids = told(scrape.tmdb_id, scrape.imdb_id.as_deref());
    let mut created = false;
    let id = if let Some(file_id) = written.manual {
        let linked: Option<i64> = tx
            .query_row(
                "SELECT movie_id FROM movie_files WHERE file_id = ?1",
                params![file_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        match linked {
            Some(id) if describes(tx, Owner::Movie, id as u64, &scrape.title, scrape.tmdb_id)? => {
                id as u64
            }
            _ => return settle(tx, source_id, item_id, Owner::Movie, None),
        }
    } else if written.auto.is_empty() {
        return Ok(());
    } else {
        let found = match known_entry(tx, source_id, item_id, Owner::Movie)? {
            Some(old) if rematched(tx, source_id, item_id, Owner::Movie, old, &ids)? => {
                let named =
                    find_movie_by_external_ids(tx, scrape.tmdb_id, scrape.imdb_id.as_deref())?;
                let mine = |file: u64, _: u64, _: &str| written.all.contains(&file);
                match named {
                    Some(named) => Some(named),
                    None if holds_other_files(tx, Owner::Movie, old, &mine)? => None,
                    None => Some(old),
                }
            }
            Some(old) => Some(old),
            None => find_movie_identity(tx, scrape, &written.auto, MatchOrigin::Auto)?,
        };
        match found {
            Some(id) => id,
            None => {
                created = true;
                let bare = MovieScrape {
                    original_title: None,
                    overview: None,
                    runtime_ms: None,
                    rating: None,
                    genres: Vec::new(),
                    tmdb_id: None,
                    imdb_id: None,
                    people: Vec::new(),
                    images: Vec::new(),
                    ..scrape.clone()
                };
                insert_movie(tx, &bare, MatchOrigin::Auto, now)?
            }
        }
    };
    settle(tx, source_id, item_id, Owner::Movie, Some(id))?;
    // Merged before linking, so a new entry still counts as unclaimed.
    merge_entry(
        tx,
        source_id,
        item_id,
        Owner::Movie,
        id,
        Incoming {
            created,
            ids: Some(ids),
            fields: vec![
                ("title", text(Some(&scrape.title))),
                ("original_title", text(scrape.original_title.as_deref())),
                (
                    "sort_title",
                    text(Some(&sort_title_or(
                        scrape.sort_title.as_deref(),
                        &scrape.title,
                    ))),
                ),
                ("year", number(scrape.year.map(u64::from))),
                ("overview", text(scrape.overview.as_deref())),
                ("runtime_ms", number(scrape.runtime_ms)),
                ("rating", scrape.rating.map_or(Value::Null, Value::from)),
                ("tmdb_id", number(scrape.tmdb_id)),
                ("imdb_id", text(scrape.imdb_id.as_deref())),
            ],
            genres: &scrape.genres,
            people: &scrape.people,
            images,
        },
        now,
    )?;
    if !written.auto.is_empty() {
        apply_links_in_tx(tx, &written.auto, &FileTarget::Movie(id), MatchOrigin::Auto)?;
        for file_id in &written.auto {
            set_movie_part_in_tx(tx, *file_id, None)?;
        }
    }
    Ok(())
}

/// The files of a series' episodes in this page.
fn episode_files<'a>(entries: &'a [ServerEntry], series: &str) -> Vec<&'a ServerFile> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            ServerEntry::Episode {
                series_id, files, ..
            } if series_id == series => Some(files),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Returns whether the series now belongs to another entry than before.
#[allow(clippy::too_many_arguments)]
fn apply_show(
    tx: &Transaction<'_>,
    source_id: u64,
    item_id: &str,
    folder: &str,
    scrape: &ShowScrape,
    images: &[ServerImageRef],
    episodes: &[&ServerFile],
    now: i64,
) -> Result<bool, StorageError> {
    let known = known_entry(tx, source_id, item_id, Owner::Show)?;
    // A series without a single episode stays out of the library.
    if known.is_none() && episodes.is_empty() {
        return Ok(false);
    }
    let ids = told(scrape.tmdb_id, scrape.imdb_id.as_deref());
    let found = match known {
        Some(old) if rematched(tx, source_id, item_id, Owner::Show, old, &ids)? => {
            let named = find_show_by_external_ids(tx, scrape.tmdb_id, scrape.imdb_id.as_deref())?;
            let prefix = format!("{folder}/");
            let mine = |_: u64, source: u64, locator: &str| {
                source == source_id && locator.starts_with(&prefix)
            };
            match named {
                Some(named) => Some(named),
                None if holds_other_files(tx, Owner::Show, old, &mine)? => None,
                None => Some(old),
            }
        }
        Some(old) => Some(old),
        None => {
            let mut same = Vec::new();
            for file in episodes {
                same.extend(same_file::elsewhere(
                    tx,
                    file.size_bytes,
                    &file.source_name,
                )?);
            }
            match find_show_by_external_ids(tx, scrape.tmdb_id, scrape.imdb_id.as_deref())? {
                Some(id) => Some(id),
                None => match same_file::show_holding(tx, &same)? {
                    Some(id) => Some(id),
                    None => find_named_show(
                        tx,
                        scrape,
                        crate::ShowByName { season_year: None },
                        &[],
                        MatchOrigin::Auto,
                    )?,
                },
            }
        }
    };
    let (id, created) = match found {
        Some(id) => (id, false),
        None => {
            let bare = ShowScrape {
                original_title: None,
                overview: None,
                rating: None,
                genres: Vec::new(),
                tmdb_id: None,
                imdb_id: None,
                people: Vec::new(),
                images: Vec::new(),
                ..scrape.clone()
            };
            (insert_show(tx, &bare, MatchOrigin::Auto, now)?, true)
        }
    };
    settle(tx, source_id, item_id, Owner::Show, Some(id))?;
    merge_entry(
        tx,
        source_id,
        item_id,
        Owner::Show,
        id,
        Incoming {
            created,
            ids: Some(ids),
            fields: vec![
                ("title", text(Some(&scrape.title))),
                ("original_title", text(scrape.original_title.as_deref())),
                (
                    "sort_title",
                    text(Some(&sort_title_or(
                        scrape.sort_title.as_deref(),
                        &scrape.title,
                    ))),
                ),
                ("year", number(scrape.year.map(u64::from))),
                ("overview", text(scrape.overview.as_deref())),
                ("rating", scrape.rating.map_or(Value::Null, Value::from)),
                ("tmdb_id", number(scrape.tmdb_id)),
                ("imdb_id", text(scrape.imdb_id.as_deref())),
            ],
            genres: &scrape.genres,
            people: &scrape.people,
            images,
        },
        now,
    )?;
    Ok(known.is_some_and(|old| old != id))
}

/// Returns `false` if the series is not in the library.
#[allow(clippy::too_many_arguments)]
fn apply_episode(
    tx: &Transaction<'_>,
    source_id: u64,
    item_id: &str,
    series_id: &str,
    season_number: u32,
    episode_numbers: &[u32],
    scrape: &EpisodeScrape,
    images: &[ServerImageRef],
    files: &[ServerFile],
    now: i64,
) -> Result<bool, StorageError> {
    let Some(show_id) = known_entry(tx, source_id, series_id, Owner::Show)? else {
        return Ok(false);
    };
    let written = write_files(tx, source_id, files, now)?;
    let ids = if let Some(file_id) = written.manual {
        // Only data for the show the user chose.
        let mut stmt = tx.prepare(
            "SELECT e.id FROM episode_files l JOIN episodes e ON e.id = l.episode_id
             WHERE l.file_id = ?1 AND e.show_id = ?2 ORDER BY e.episode_number",
        )?;
        let ids = stmt
            .query_map(params![file_id as i64, show_id as i64], |row| {
                row.get::<_, i64>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        ids.into_iter().map(|id| id as u64).collect()
    } else if written.auto.is_empty() {
        return Ok(true);
    } else {
        // A folder source may already number this very file its own way.
        let mut same = Vec::new();
        for file_id in &written.auto {
            same = same_file::episodes(tx, *file_id, show_id)?;
            if !same.is_empty() {
                break;
            }
        }
        if same.is_empty() {
            same = ensure_episode_placeholders(tx, show_id, season_number, episode_numbers, now)?;
        }
        same
    };
    let first = ids.first().copied();
    settle(tx, source_id, item_id, Owner::Episode, first)?;
    let Some(first) = first else {
        return Ok(true);
    };
    merge_entry(
        tx,
        source_id,
        item_id,
        Owner::Episode,
        first,
        Incoming {
            created: false,
            ids: None,
            fields: vec![
                ("title", text(Some(&scrape.title))),
                ("original_title", text(scrape.original_title.as_deref())),
                ("overview", text(scrape.overview.as_deref())),
                ("runtime_ms", number(scrape.runtime_ms)),
                ("rating", scrape.rating.map_or(Value::Null, Value::from)),
                ("tmdb_id", number(scrape.tmdb_id)),
            ],
            genres: &[],
            people: &scrape.people,
            images,
        },
        now,
    )?;
    if !written.auto.is_empty() {
        let target = FileTarget::Episodes(ids);
        apply_links_in_tx(tx, &written.auto, &target, MatchOrigin::Auto)?;
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn apply_season(
    conn: &Connection,
    source_id: u64,
    item_id: &str,
    series_id: &str,
    season_number: u32,
    title: Option<&str>,
    overview: Option<&str>,
    images: &[ServerImageRef],
    now: i64,
) -> Result<(), StorageError> {
    let Some(show_id) = known_entry(conn, source_id, series_id, Owner::Show)? else {
        return Ok(());
    };
    let season: Option<i64> = conn
        .query_row(
            "SELECT id FROM seasons WHERE show_id = ?1 AND season_number = ?2",
            params![show_id as i64, season_number as i64],
            |row| row.get(0),
        )
        .optional()?;
    settle(
        conn,
        source_id,
        item_id,
        Owner::Season,
        season.map(|id| id as u64),
    )?;
    let Some(season) = season else {
        return Ok(());
    };
    merge_entry(
        conn,
        source_id,
        item_id,
        Owner::Season,
        season as u64,
        Incoming {
            created: false,
            ids: None,
            fields: vec![("title", text(title)), ("overview", text(overview))],
            genres: &[],
            people: &[],
            images,
        },
        now,
    )
}

/// Puts back what was there before an item wrote an entry, as far as the entry
/// is still as written. An entry the user matched is left alone.
fn revert_entry(
    conn: &Connection,
    owner: Owner,
    id: u64,
    prior: &str,
    written: &str,
) -> Result<(), StorageError> {
    let prior: Map<String, Value> = serde_json::from_str(prior).unwrap_or_default();
    let written: Map<String, Value> = serde_json::from_str(written).unwrap_or_default();
    let Some(current) = read_row(conn, owner, id)? else {
        return Ok(());
    };
    if current.get("match_status").and_then(Value::as_str) == Some("manual") {
        return Ok(());
    }
    let changes: Vec<(String, Value)> = written
        .iter()
        .filter(|(column, value)| {
            current
                .get(*column)
                .is_some_and(|current| same_value(current, value))
        })
        .map(|(column, _)| {
            let before = prior.get(column).cloned().unwrap_or(Value::Null);
            (column.clone(), before)
        })
        // `title` (a season's aside) and `sort_title` cannot be null.
        .filter(|(column, before)| {
            let required =
                column == "sort_title" || column == "title" && !matches!(owner, Owner::Season);
            !(required && before.is_null())
        })
        .collect();
    set_columns(conn, owner, id, &changes)?;
    if let Some(genres) = written.get("genres") {
        if read_genres(conn, owner, id)? == *genres {
            let before: Vec<String> = prior
                .get("genres")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            write_genres(conn, owner, id, &before)?;
        }
    }
    if let Some(credits) = written.get("credits") {
        if read_credits(conn, owner, id)? == *credits {
            let before = prior.get("credits").map(stored_credits).unwrap_or_default();
            replace_credits_on(conn, owner.name(), id, &before)?;
        }
    }
    Ok(())
}

/// Puts back what was there before the server wrote it, keeping manual entries.
pub(crate) fn revert_server_metadata(
    conn: &Connection,
    source_id: u64,
) -> Result<(), StorageError> {
    let rows: Vec<(String, i64, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT owner_type, owner_id, prior, written FROM server_items
             WHERE source_id = ?1 ORDER BY rowid DESC",
        )?;
        let rows = stmt
            .query_map(params![source_id as i64], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        rows
    };
    for (owner, id, prior, written) in rows {
        let owner = match owner.as_str() {
            "movie" => Owner::Movie,
            "show" => Owner::Show,
            "season" => Owner::Season,
            _ => Owner::Episode,
        };
        revert_entry(conn, owner, id as u64, &prior, &written)?;
    }
    conn.execute(
        "DELETE FROM server_items WHERE source_id = ?1",
        params![source_id as i64],
    )?;
    // Other servers list everything again, to fill what was just cleared.
    conn.execute("DELETE FROM settings WHERE key LIKE 'server_import.%'", [])?;
    Ok(())
}

impl VeloxDatabase {
    /// Writes one listed page in one transaction, so an interrupted import
    /// leaves whole items only.
    ///
    /// Blocking: performs synchronous SQLite I/O.
    pub fn apply_server_page(
        &self,
        source_id: u64,
        entries: &[ServerEntry],
    ) -> Result<ServerPageReport, StorageError> {
        let mut report = ServerPageReport::default();
        if entries.is_empty() {
            return Ok(report);
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        require_source(&tx, source_id)?;
        let now = now_epoch_sec();
        for entry in entries {
            match entry {
                ServerEntry::Movie {
                    item_id,
                    scrape,
                    images,
                    files,
                } => apply_movie(&tx, source_id, item_id, scrape, images, files, now)?,
                ServerEntry::Show {
                    item_id,
                    folder,
                    scrape,
                    images,
                } => {
                    let listed = episode_files(entries, item_id);
                    let moved = apply_show(
                        &tx, source_id, item_id, folder, scrape, images, &listed, now,
                    )?;
                    report.moved_shows += u64::from(moved);
                }
                ServerEntry::Season {
                    item_id,
                    series_id,
                    season_number,
                    title,
                    overview,
                    images,
                } => apply_season(
                    &tx,
                    source_id,
                    item_id,
                    series_id,
                    *season_number,
                    title.as_deref(),
                    overview.as_deref(),
                    images,
                    now,
                )?,
                ServerEntry::Episode {
                    item_id,
                    series_id,
                    season_number,
                    episode_numbers,
                    scrape,
                    images,
                    files,
                } => {
                    let applied = apply_episode(
                        &tx,
                        source_id,
                        item_id,
                        series_id,
                        *season_number,
                        episode_numbers,
                        scrape,
                        images,
                        files,
                        now,
                    )?;
                    report.skipped_episodes += u64::from(!applied);
                }
            }
        }
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(report)
    }

    /// Marks the files of a library as missing unless `keep` says otherwise.
    /// Call it only after the library was listed completely.
    ///
    /// Blocking: performs synchronous SQLite I/O.
    pub fn mark_server_files_missing(
        &self,
        source_id: u64,
        library: &str,
        keep: &dyn Fn(&str) -> bool,
    ) -> Result<u64, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let files: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, locator FROM files
                 WHERE source_id = ?1 AND missing_since_epoch_sec IS NULL
                   AND substr(locator, 1, length(?2) + 1) = ?2 || '/'",
            )?;
            let rows = stmt
                .query_map(params![source_id as i64, library], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<_, _>>()?;
            rows
        };
        let now = now_epoch_sec();
        let mut marked = 0;
        for (id, locator) in files {
            if !keep(&locator) {
                tx.execute(
                    "UPDATE files SET missing_since_epoch_sec = ?1 WHERE id = ?2",
                    params![now, id],
                )?;
                marked += 1;
            }
        }
        if marked > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(marked)
    }

    /// Records a finished import where a folder scan would record itself.
    ///
    /// Blocking: performs synchronous SQLite I/O.
    pub fn record_server_import(
        &self,
        source_id: u64,
        scope: &str,
        started_at_epoch_sec: i64,
        files_seen: u64,
    ) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "INSERT INTO scans (
                source_id, scope, started_at_epoch_sec, finished_at_epoch_sec, status, files_seen
             ) VALUES (?1, ?2, ?3, ?4, 'completed', ?5)",
            params![
                source_id as i64,
                scope,
                started_at_epoch_sec,
                now_epoch_sec(),
                files_seen as i64
            ],
        )?;
        trim_scans(&conn, source_id as i64)?;
        Ok(())
    }

    /// The name of a media server file: the stored one, else the title it is
    /// linked to, never its id. `None` for other kinds of source.
    ///
    /// Blocking: performs synchronous SQLite I/O.
    pub fn server_file_name(
        &self,
        source_id: u64,
        locator: &str,
    ) -> Result<Option<String>, StorageError> {
        let conn = self.read_conn()?;
        let found: Option<Option<String>> = conn
            .query_row(
                "SELECT COALESCE(
                    (SELECT NULLIF(f.display_name, '') FROM files f
                     WHERE f.source_id = s.id AND f.locator = ?2),
                    (SELECT m.title FROM files f JOIN movie_files l ON l.file_id = f.id
                     JOIN movies m ON m.id = l.movie_id
                     WHERE f.source_id = s.id AND f.locator = ?2),
                    (SELECT e.title FROM files f JOIN episode_files l ON l.file_id = f.id
                     JOIN episodes e ON e.id = l.episode_id
                     WHERE f.source_id = s.id AND f.locator = ?2))
                 FROM sources s WHERE s.id = ?1 AND s.kind IN ('jellyfin', 'emby')",
                params![source_id as i64, locator],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.map(|name| name.unwrap_or_else(|| "Video".to_string())))
    }

    /// Names a server file that was stored by playing it, not by an import.
    ///
    /// Blocking: performs synchronous SQLite I/O.
    pub fn set_display_name_if_empty(
        &self,
        source_id: u64,
        locator: &str,
        name: &str,
    ) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "UPDATE files SET display_name = ?3
             WHERE source_id = ?1 AND locator = ?2 AND display_name = ''",
            params![source_id as i64, locator, name],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_a_digit_off_is_the_same_number() {
        for tenths in 1..=100u32 {
            let exact = f64::from(tenths) / 10.0;
            let off = f64::from_bits(exact.to_bits() + 1);
            assert!(
                same_value(&Value::from(exact), &Value::from(off)),
                "{exact}"
            );
            let other = Value::from(exact + 0.1);
            assert!(!same_value(&Value::from(exact), &other), "{exact}");
        }
        assert!(!same_value(&Value::from(1), &Value::from("1")));
    }
}
