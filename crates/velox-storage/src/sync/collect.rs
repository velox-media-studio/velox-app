//! Turns the queue of local changes into records.

use super::record::{self, Record, PROGRESS, SETTING, SOURCE, TRACKS, VERSION};
use super::schema::{KIND_PROGRESS, KIND_SETTING, KIND_SOURCE, KIND_TRACKS, NOW_MS};
use super::Config;
use crate::StorageError;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use velox_model::library::WATCHED_PERCENT;

/// Kinds of source whose server keeps the progress.
pub(crate) const SERVER_KINDS: &str = "('jellyfin', 'emby', 'plex')";

pub(crate) fn now_ms(conn: &Connection) -> Result<i64, StorageError> {
    Ok(conn.query_row(&format!("SELECT {NOW_MS}"), [], |row| row.get(0))?)
}

/// A record as the local rows have it.
struct Candidate {
    kind: &'static str,
    /// The fields this version knows.
    known: Map<String, Value>,
    deleted: bool,
    changed_ms: i64,
    fresh: bool,
}

type Candidates = BTreeMap<String, Candidate>;

fn add(candidates: &mut Candidates, kind: &'static str, key: &str, mut candidate: Candidate) {
    let name = record::name_of(kind, key);
    if let Some(other) = candidates.get(&name) {
        candidate.fresh |= other.fresh;
        candidate.changed_ms = candidate.changed_ms.max(other.changed_ms);
    }
    candidates.insert(name, candidate);
}

fn fields(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// Keeps the rows at the time of the record that carries them.
pub(crate) fn restamp(conn: &Connection, old_ms: i64, new_ms: i64) -> Result<(), StorageError> {
    if old_ms <= 0 {
        return Ok(());
    }
    for table in ["play_states", "track_choices"] {
        conn.prepare_cached(&format!(
            "UPDATE {table} SET changed_ms = ?2 WHERE changed_ms = ?1"
        ))?
        .execute([old_ms, new_ms])?;
    }
    Ok(())
}

/// Puts rows that were there before the queue in it, once.
fn sweep(conn: &Connection) -> Result<(), StorageError> {
    let swept: bool = conn.query_row("SELECT swept FROM sync_config", [], |row| row.get(0))?;
    if swept {
        return Ok(());
    }
    for select in [
        format!(
            "SELECT {KIND_SOURCE}, CAST(id AS TEXT), created_at_epoch_sec * 1000
             FROM sources WHERE removed_at_epoch_sec IS NULL"
        ),
        format!(
            "SELECT {KIND_PROGRESS}, CAST(file_id AS TEXT),
                    CASE WHEN changed_ms > 0 THEN changed_ms
                         ELSE updated_at_epoch_sec * 1000 END
             FROM play_states"
        ),
        format!(
            "SELECT {KIND_TRACKS}, scope_id || char(31) || slot, changed_ms FROM track_choices"
        ),
        format!("SELECT {KIND_SETTING}, name, 0 FROM sync_settings"),
    ] {
        conn.execute(
            &format!(
                "INSERT OR IGNORE INTO sync_dirty (kind, key, changed_ms, fresh)
                 SELECT *, 0 FROM ({select})"
            ),
            [],
        )?;
    }
    conn.execute("UPDATE sync_config SET swept = 1", [])?;
    Ok(())
}

/// Builds records for everything queued. Returns the names whose record is
/// newer than the local rows, which the caller writes back.
pub(crate) fn collect(conn: &Connection, config: &Config) -> Result<Vec<String>, StorageError> {
    sweep(conn)?;
    let dirty: Vec<(i64, String, i64, bool)> = {
        let mut statement =
            conn.prepare_cached("SELECT kind, key, changed_ms, fresh FROM sync_dirty")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    if dirty.is_empty() {
        return Ok(Vec::new());
    }
    let mut candidates = Candidates::new();
    for (kind, key, changed_ms, fresh) in dirty {
        match kind {
            KIND_SOURCE => source(conn, &key, changed_ms, fresh, &mut candidates)?,
            KIND_PROGRESS => progress(conn, &key, changed_ms, fresh, &mut candidates)?,
            KIND_TRACKS => tracks(conn, &key, changed_ms, fresh, &mut candidates)?,
            KIND_SETTING => setting(conn, &key, changed_ms, fresh, &mut candidates)?,
            _ => {}
        }
    }
    conn.execute("DELETE FROM sync_dirty", [])?;
    let mut newer = Vec::new();
    for (name, candidate) in candidates {
        if !commit(conn, config, &name, candidate)? {
            newer.push(name);
        }
    }
    Ok(newer)
}

/// Lays the local fields over the stored record. False when the stored record
/// is the newer of the two and stays.
fn commit(
    conn: &Connection,
    config: &Config,
    name: &str,
    candidate: Candidate,
) -> Result<bool, StorageError> {
    let previous = record::load(conn, name)?;
    let mut content = previous
        .as_ref()
        .map(|held| record::object(&held.record.content))
        .unwrap_or_default();
    let version = record::number(&content, "v").unwrap_or(0).max(VERSION);
    for (key, value) in candidate.known {
        // A nested object keeps the fields this version does not know.
        match (content.get_mut(&key), value) {
            (Some(Value::Object(old)), Value::Object(new)) if key == "file" => old.extend(new),
            (_, value) => {
                content.insert(key, value);
            }
        }
    }
    content.insert("v".into(), json!(version));
    let content = record::canonical(&Value::Object(content));
    if let Some(held) = &previous {
        // Choosing the same track again is a choice of its own; anything else
        // that says nothing new leaves the record and its time alone.
        let again = candidate.kind == TRACKS
            && candidate.fresh
            && candidate.changed_ms > held.record.modified_ms;
        if !again
            && held.record.deleted == candidate.deleted
            && record::same_content(&held.record.content, &content)
        {
            restamp(conn, candidate.changed_ms, held.record.modified_ms)?;
            return Ok(true);
        }
    }
    let mut modified_ms = candidate.changed_ms;
    if candidate.fresh {
        // A change made here comes after the record it replaces, even when
        // this clock is behind the one that wrote that.
        if let Some(held) = &previous {
            modified_ms = modified_ms.max(held.record.modified_ms + 1);
        }
    }
    if modified_ms != candidate.changed_ms {
        restamp(conn, candidate.changed_ms, modified_ms)?;
    }
    let next = Record {
        name: name.to_string(),
        kind: candidate.kind.to_string(),
        content,
        modified_ms,
        device_id: config.device_id.clone(),
        deleted: candidate.deleted,
    };
    if let Some(held) = &previous {
        if !candidate.fresh && record::compare(&next, &held.record).is_lt() {
            return Ok(false);
        }
    }
    record::queue(conn, previous.as_ref(), next)?;
    Ok(true)
}

/// The folder entries of a source, each keeping the time it last changed.
fn timed(previous: Option<&Value>, entries: Vec<Map<String, Value>>, changed_ms: i64) -> Value {
    let previous: &[Value] = previous
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    Value::Array(
        entries
            .into_iter()
            .map(|entry| {
                let old = previous
                    .iter()
                    .filter_map(Value::as_object)
                    .find(|old| old.get("path") == entry.get("path"));
                let mut next = old.cloned().unwrap_or_default();
                let same = old.is_some_and(|old| {
                    entry.iter().all(|(key, value)| old.get(key) == Some(value))
                });
                next.extend(entry);
                if !same {
                    next.insert("t".into(), json!(changed_ms));
                }
                Value::Object(next)
            })
            .collect(),
    )
}

fn source(
    conn: &Connection,
    key: &str,
    changed_ms: i64,
    fresh: bool,
    candidates: &mut Candidates,
) -> Result<(), StorageError> {
    let row = conn
        .query_row(
            "SELECT id, uuid, kind, name, address, options, sort_order,
                    removed_at_epoch_sec IS NOT NULL, credential_ref IS NOT NULL
             FROM sources WHERE id = CAST(?1 AS INTEGER) AND kind != 'local'",
            [key],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, bool>(7)?,
                    row.get::<_, bool>(8)?,
                ))
            },
        )
        .optional()?;
    let Some((id, uuid, kind, name, address, options, sort_order, removed, password)) = row else {
        return Ok(());
    };
    let previous = record::load(conn, &record::name_of(SOURCE, &uuid))?
        .map(|held| record::object(&held.record.content))
        .unwrap_or_default();
    let entries = |sql: &str, second: &str| -> Result<Vec<Map<String, Value>>, StorageError> {
        let mut statement = conn.prepare_cached(sql)?;
        let rows = statement.query_map([id], |row| {
            let mut entry = Map::new();
            entry.insert("path".into(), json!(row.get::<_, String>(0)?));
            if second == "order" {
                entry.insert("order".into(), json!(row.get::<_, i64>(1)?));
            } else {
                entry.insert("included".into(), json!(row.get::<_, bool>(1)?));
                entry.insert("kind".into(), json!(row.get::<_, String>(2)?));
            }
            Ok(entry)
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    };
    let folders = entries(
        "SELECT path, included, kind FROM library_folders WHERE source_id = ?1 ORDER BY path",
        "included",
    )?;
    let pinned = entries(
        "SELECT path, sort_order FROM pinned_folders WHERE source_id = ?1 ORDER BY path",
        "order",
    )?;
    // Removing forgets the password reference; the record keeps saying
    // whether the source had one.
    let password = if removed {
        previous
            .get("password")
            .and_then(Value::as_bool)
            .unwrap_or(password)
    } else {
        password
    };
    let options = match serde_json::from_str::<Value>(&options) {
        Ok(value @ Value::Object(_)) => value,
        _ => json!({}),
    };
    let known = fields(json!({
        "uuid": uuid,
        "type": kind,
        "name": name,
        "address": address,
        "options": options,
        "sort_order": sort_order,
        "password": password,
        "folders": timed(previous.get("folders"), folders, changed_ms),
        "pinned": timed(previous.get("pinned"), pinned, changed_ms),
    }));
    add(
        candidates,
        SOURCE,
        &uuid,
        Candidate {
            kind: SOURCE,
            known,
            deleted: removed,
            changed_ms,
            fresh,
        },
    );
    Ok(())
}

/// The files of one title.
const MOVIE_FILES: &str = "SELECT mf.file_id FROM movies m
     JOIN movie_files mf ON mf.movie_id = m.id AND COALESCE(mf.part, 0) = ?2
     WHERE m.tmdb_id = ?1";
const EPISODE_FILES: &str = "SELECT ef.file_id FROM shows sh
     JOIN episodes e ON e.show_id = sh.id AND e.season_number = ?2 AND e.episode_number = ?3
     JOIN episode_files ef ON ef.episode_id = e.id
     WHERE sh.tmdb_id = ?1";

struct Title {
    key: String,
    scope: Map<String, Value>,
    files: &'static str,
    values: Vec<i64>,
}

/// The titles a file is recognized as, by which its progress is kept.
fn titles(conn: &Connection, file_id: i64) -> Result<Vec<Title>, StorageError> {
    let movie: Option<(i64, i64)> = conn
        .prepare_cached(
            "SELECT m.tmdb_id, COALESCE(mf.part, 0) FROM movie_files mf
             JOIN movies m ON m.id = mf.movie_id
             WHERE mf.file_id = ?1 AND m.tmdb_id IS NOT NULL",
        )?
        .query_row([file_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    if let Some((tmdb, part)) = movie {
        return Ok(vec![Title {
            key: format!("movie:{tmdb}:{part}"),
            scope: fields(json!({ "scope": "movie", "tmdb": tmdb, "part": part })),
            files: MOVIE_FILES,
            values: vec![tmdb, part],
        }]);
    }
    let mut statement = conn.prepare_cached(
        "SELECT DISTINCT sh.tmdb_id, e.season_number, e.episode_number
         FROM episode_files ef
         JOIN episodes e ON e.id = ef.episode_id
         JOIN shows sh ON sh.id = e.show_id
         WHERE ef.file_id = ?1 AND sh.tmdb_id IS NOT NULL
         ORDER BY 1, 2, 3",
    )?;
    let rows = statement.query_map([file_id], |row| {
        let (tmdb, season, episode): (i64, i64, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        Ok(Title {
            key: format!("episode:{tmdb}:{season}:{episode}"),
            scope: fields(json!({
                "scope": "episode", "tmdb": tmdb, "season": season, "episode": episode
            })),
            files: EPISODE_FILES,
            values: vec![tmdb, season, episode],
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

struct FileFacts {
    uuid: Option<String>,
    path: String,
    size: i64,
    episodes: i64,
}

impl FileFacts {
    /// A local folder's id and paths mean nothing on another device.
    fn content(&self) -> Value {
        let name = self.path.rsplit('/').next().unwrap_or_default();
        match &self.uuid {
            Some(uuid) => {
                json!({ "source": uuid, "path": self.path, "name": name, "size": self.size })
            }
            None => json!({ "source": null, "path": null, "name": name, "size": self.size }),
        }
    }
}

/// `None` when the file is gone or its server keeps the progress.
fn file_facts(conn: &Connection, file_id: i64) -> Result<Option<FileFacts>, StorageError> {
    let sql = format!(
        "SELECT CASE WHEN s.kind = 'local' THEN NULL ELSE s.uuid END, f.locator, f.size_bytes,
                MAX(1, (SELECT COUNT(*) FROM episode_files WHERE file_id = f.id))
         FROM files f JOIN sources s ON s.id = f.source_id
         WHERE f.id = ?1 AND s.kind NOT IN {SERVER_KINDS}"
    );
    Ok(conn
        .prepare_cached(&sql)?
        .query_row([file_id], |row| {
            Ok(FileFacts {
                uuid: row.get(0)?,
                path: row.get(1)?,
                size: row.get(2)?,
                episodes: row.get(3)?,
            })
        })
        .optional()?)
}

struct State {
    file_id: i64,
    position_ms: i64,
    duration_ms: i64,
    watched: bool,
    played_at: Option<i64>,
}

/// The state of a title: where its file played last is, and whether any of its
/// files is watched.
fn state(conn: &Connection, files: &str, values: &[i64]) -> Result<Option<State>, StorageError> {
    let sql = format!(
        "SELECT ps.file_id, ps.position_ms, ps.duration_ms,
                MAX(ps.watched != 0 OR (ps.duration_ms > 0
                    AND ps.position_ms * 100 >= ps.duration_ms * {WATCHED_PERCENT})) OVER (),
                ps.last_played_at_epoch_sec
         FROM play_states ps
         JOIN files f ON f.id = ps.file_id
         JOIN sources s ON s.id = f.source_id
         WHERE ps.file_id IN ({files}) AND s.kind NOT IN {SERVER_KINDS}
         ORDER BY ps.last_played_at_epoch_sec IS NULL, ps.last_played_at_epoch_sec DESC,
                  ps.changed_ms DESC, ps.updated_at_epoch_sec DESC, ps.file_id DESC
         LIMIT 1"
    );
    Ok(conn
        .prepare_cached(&sql)?
        .query_row(rusqlite::params_from_iter(values), |row| {
            Ok(State {
                file_id: row.get(0)?,
                position_ms: row.get(1)?,
                duration_ms: row.get(2)?,
                watched: row.get(3)?,
                played_at: row.get(4)?,
            })
        })
        .optional()?)
}

fn progress(
    conn: &Connection,
    key: &str,
    changed_ms: i64,
    fresh: bool,
    candidates: &mut Candidates,
) -> Result<(), StorageError> {
    let Ok(file_id) = key.parse::<i64>() else {
        return Ok(());
    };
    let Some(file) = file_facts(conn, file_id)? else {
        return Ok(());
    };
    let mut titles = titles(conn, file_id)?;
    if titles.is_empty() {
        let Some(uuid) = &file.uuid else {
            return Ok(());
        };
        titles.push(Title {
            key: format!("file:{uuid}:{}", file.path),
            scope: fields(json!({ "scope": "file", "source": uuid, "path": file.path })),
            files: "?1",
            values: vec![file_id],
        });
    }
    for title in titles {
        let state = state(conn, title.files, &title.values)?;
        let mut known = title.scope;
        let deleted = state.is_none();
        match state {
            Some(state) => {
                let played = file_facts(conn, state.file_id)?;
                let played = played.as_ref().unwrap_or(&file);
                known.extend(fields(json!({
                    "file": played.content(),
                    "span": played.episodes,
                    "position_ms": state.position_ms,
                    "duration_ms": state.duration_ms,
                    "watched": state.watched,
                    "played_at_ms": state.played_at.map(|seconds| seconds * 1000),
                })));
            }
            None => {
                known.insert("file".into(), file.content());
            }
        }
        add(
            candidates,
            PROGRESS,
            &title.key,
            Candidate {
                kind: PROGRESS,
                known,
                deleted,
                changed_ms,
                fresh,
            },
        );
    }
    Ok(())
}

/// A scope's key and the fields that name it in a record.
type Scoped = (String, Map<String, Value>);

/// The scope of a local choice as every device names it.
fn global_scope(conn: &Connection, scope: &str) -> Result<Option<Scoped>, StorageError> {
    let mut parts = scope.splitn(3, ':');
    let (kind, id) = (parts.next().unwrap_or_default(), parts.next());
    let Some(id) = id.and_then(|id| id.parse::<i64>().ok()) else {
        return Ok(None);
    };
    match kind {
        "movie" | "show" => {
            let table = if kind == "movie" { "movies" } else { "shows" };
            let tmdb: Option<i64> = conn
                .query_row(
                    &format!("SELECT tmdb_id FROM {table} WHERE id = ?1"),
                    [id],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            Ok(tmdb.map(|tmdb| {
                (
                    format!("{kind}:{tmdb}"),
                    fields(json!({ "scope": kind, "tmdb": tmdb })),
                )
            }))
        }
        "folder" => {
            let folder = parts.next().unwrap_or_default();
            let uuid: Option<String> = conn
                .query_row(
                    "SELECT uuid FROM sources WHERE id = ?1 AND kind != 'local'",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(uuid.map(|uuid| {
                (
                    format!("folder:{uuid}:{folder}"),
                    fields(json!({ "scope": "folder", "source": uuid, "folder": folder })),
                )
            }))
        }
        _ => Ok(None),
    }
}

fn tracks(
    conn: &Connection,
    key: &str,
    changed_ms: i64,
    fresh: bool,
    candidates: &mut Candidates,
) -> Result<(), StorageError> {
    let Some((scope, slot)) = key.split_once('\u{1f}') else {
        return Ok(());
    };
    let Some((global, mut known)) = global_scope(conn, scope)? else {
        return Ok(());
    };
    let choice: Option<String> = conn
        .query_row(
            "SELECT choice FROM track_choices WHERE scope_id = ?1 AND slot = ?2",
            params![scope, slot],
            |row| row.get(0),
        )
        .optional()?;
    // `movie:1:audio`, `folder:<uuid>:audio:<path>`.
    let key = match global.strip_prefix("folder:") {
        Some(rest) => {
            let (uuid, path) = rest.split_once(':').unwrap_or((rest, ""));
            format!("folder:{uuid}:{slot}:{path}")
        }
        None => format!("{global}:{slot}"),
    };
    known.insert("slot".into(), json!(slot));
    let deleted = choice.is_none();
    if let Some(choice) = choice {
        let mut choice: Value = serde_json::from_str(&choice).unwrap_or(Value::Null);
        // The file a track was chosen in is this device's number for it.
        if let Some(track) = choice.get_mut("Track").and_then(Value::as_object_mut) {
            track.insert("file_id".into(), Value::Null);
        }
        known.insert("choice".into(), choice);
    }
    add(
        candidates,
        TRACKS,
        &key,
        Candidate {
            kind: TRACKS,
            known,
            deleted,
            changed_ms,
            fresh,
        },
    );
    Ok(())
}

fn setting(
    conn: &Connection,
    name: &str,
    changed_ms: i64,
    fresh: bool,
    candidates: &mut Candidates,
) -> Result<(), StorageError> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM sync_settings WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .optional()?;
    let mut known = fields(json!({ "name": name }));
    let deleted = value.is_none();
    if let Some(value) = value {
        known.insert("value".into(), json!(value));
    }
    add(
        candidates,
        SETTING,
        name,
        Candidate {
            kind: SETTING,
            known,
            deleted,
            changed_ms,
            fresh,
        },
    );
    Ok(())
}
