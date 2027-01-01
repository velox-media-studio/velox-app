//! One record, how two copies of it compare, and how it is kept.

use crate::StorageError;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;

pub(crate) const SOURCE: &str = "source";
pub(crate) const PROGRESS: &str = "progress";
pub(crate) const TRACKS: &str = "tracks";
pub(crate) const SETTING: &str = "setting";
pub(crate) const DEVICE: &str = "device";
pub(crate) const VERSION: i64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    pub name: String,
    pub kind: String,
    pub content: String,
    pub modified_ms: i64,
    pub device_id: String,
    pub deleted: bool,
}

/// A record with what is known about the store's copy.
#[derive(Debug, Clone)]
pub(crate) struct Held {
    pub record: Record,
    pub server_tag: Option<Vec<u8>>,
    pub server_ms: Option<i64>,
    pub queued: bool,
    pub revision: i64,
}

impl Held {
    pub fn new(record: Record) -> Self {
        Self {
            record,
            server_tag: None,
            server_ms: None,
            queued: false,
            revision: 0,
        }
    }
}

/// `<kind>.<first 32 hex digits of SHA-256(key)>`.
pub(crate) fn name_of(kind: &str, key: &str) -> String {
    let mut name = format!("{kind}.");
    for byte in Sha256::digest(key.as_bytes()).iter().take(16) {
        name.push_str(&format!("{byte:02x}"));
    }
    name
}

/// The content as an object; empty when it cannot be read.
pub(crate) fn object(content: &str) -> Map<String, Value> {
    match serde_json::from_str(content) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// The same value always gives the same text.
pub(crate) fn canonical(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                Value::Object(
                    keys.into_iter()
                        .map(|key| (key.clone(), sorted(&map[key])))
                        .collect(),
                )
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    sorted(value).to_string()
}

pub(crate) fn same_content(left: &str, right: &str) -> bool {
    match (
        serde_json::from_str::<Value>(left),
        serde_json::from_str::<Value>(right),
    ) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

pub(crate) fn text<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

pub(crate) fn number(map: &Map<String, Value>, key: &str) -> Option<i64> {
    map.get(key).and_then(Value::as_i64)
}

/// The uuid a retired source points to.
pub(crate) fn replaced_by(record: &Record) -> Option<String> {
    if record.kind != SOURCE {
        return None;
    }
    text(&object(&record.content), "replaced_by").map(str::to_string)
}

/// Which of two copies of a name wins; every device answers the same.
///
/// A retired source stays retired, and of two targets the smaller stays.
/// Otherwise the later time wins, then the larger device, then the larger
/// content.
pub(crate) fn compare(left: &Record, right: &Record) -> Ordering {
    let retired = match (replaced_by(left), replaced_by(right)) {
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (Some(left), Some(right)) => right.cmp(&left),
        (None, None) => Ordering::Equal,
    };
    retired
        .then_with(|| left.modified_ms.cmp(&right.modified_ms))
        .then_with(|| left.device_id.cmp(&right.device_id))
        .then_with(|| left.deleted.cmp(&right.deleted))
        .then_with(|| {
            if same_content(&left.content, &right.content) {
                Ordering::Equal
            } else {
                left.content.cmp(&right.content)
            }
        })
}

const COLUMNS: &str = "name, kind, content, modified_ms, device_id, deleted, \
     server_tag, server_ms, queued, revision";

fn held_from_row(row: &Row<'_>) -> rusqlite::Result<Held> {
    Ok(Held {
        record: Record {
            name: row.get(0)?,
            kind: row.get(1)?,
            content: row.get(2)?,
            modified_ms: row.get(3)?,
            device_id: row.get(4)?,
            deleted: row.get(5)?,
        },
        server_tag: row.get(6)?,
        server_ms: row.get(7)?,
        queued: row.get(8)?,
        revision: row.get(9)?,
    })
}

pub(crate) fn load(conn: &Connection, name: &str) -> Result<Option<Held>, StorageError> {
    let sql = format!("SELECT {COLUMNS} FROM sync_records WHERE name = ?1");
    Ok(conn
        .prepare_cached(&sql)?
        .query_row([name], held_from_row)
        .optional()?)
}

pub(crate) fn load_kind(conn: &Connection, kind: &str) -> Result<Vec<Held>, StorageError> {
    let sql = format!("SELECT {COLUMNS} FROM sync_records WHERE kind = ?1 ORDER BY name");
    let mut statement = conn.prepare_cached(&sql)?;
    let rows = statement.query_map([kind], held_from_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The columns a record is found by.
#[derive(Default)]
struct Found {
    movie_tmdb: Option<i64>,
    part: Option<i64>,
    show_tmdb: Option<i64>,
    season: Option<i64>,
    episode: Option<i64>,
    source_uuid: Option<String>,
    path: Option<String>,
}

fn found(record: &Record) -> Found {
    let map = object(&record.content);
    let mut found = Found::default();
    match (record.kind.as_str(), text(&map, "scope")) {
        (SOURCE, _) => found.source_uuid = text(&map, "uuid").map(str::to_string),
        (PROGRESS | TRACKS, Some(scope)) => {
            match scope {
                "movie" => {
                    found.movie_tmdb = number(&map, "tmdb");
                    found.part = Some(number(&map, "part").unwrap_or(0));
                }
                "show" => found.show_tmdb = number(&map, "tmdb"),
                "episode" => {
                    found.show_tmdb = number(&map, "tmdb");
                    found.season = number(&map, "season");
                    found.episode = number(&map, "episode");
                }
                _ => {}
            }
            // Progress names the file that was played, whatever its key.
            let file = match map.get("file") {
                Some(Value::Object(file)) => file,
                _ => &map,
            };
            found.source_uuid = text(file, "source").map(str::to_string);
            found.path = text(file, "path")
                .or_else(|| text(&map, "folder"))
                .map(str::to_string);
        }
        _ => {}
    }
    found
}

pub(crate) fn put(conn: &Connection, held: &Held) -> Result<(), StorageError> {
    let record = &held.record;
    let found = found(record);
    conn.prepare_cached(
        "INSERT OR REPLACE INTO sync_records (
             name, kind, content, modified_ms, device_id, deleted, server_tag, server_ms,
             queued, revision, movie_tmdb, part, show_tmdb, season, episode, source_uuid, path
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
    )?
    .execute(params![
        record.name,
        record.kind,
        record.content,
        record.modified_ms,
        record.device_id,
        record.deleted,
        held.server_tag,
        held.server_ms,
        held.queued,
        held.revision,
        found.movie_tmdb,
        found.part,
        found.show_tmdb,
        found.season,
        found.episode,
        found.source_uuid,
        found.path,
    ])?;
    Ok(())
}

/// Stores a record made on this device, to be sent.
pub(crate) fn queue(
    conn: &Connection,
    previous: Option<&Held>,
    record: Record,
) -> Result<(), StorageError> {
    let mut held = Held::new(record);
    held.queued = true;
    if let Some(previous) = previous {
        held.server_tag = previous.server_tag.clone();
        held.server_ms = previous.server_ms;
        held.revision = previous.revision + 1;
    }
    put(conn, &held)
}
