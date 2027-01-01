//! Writes records back into the library's own rows. Runs with the queue muted,
//! so that nothing written here counts as a change made on this device.

use super::collect::{now_ms, SERVER_KINDS};
use super::merge;
use super::record::{self, Held, SETTING, SOURCE, TRACKS};
use super::schema::{KIND_PROGRESS, KIND_TRACKS};
use super::{Config, SyncOutcome};
use crate::sources::validate_source_parts;
use crate::util::{bump_revision, source_kind_from_str, source_kind_str};
use crate::StorageError;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use velox_model::library::{FolderKind, LibraryFolderRule, SourceKind, WATCHED_PERCENT};

/// Which progress records to write back.
pub(crate) enum Scope<'a> {
    All,
    Names(&'a BTreeSet<String>),
    /// Those waiting for files that have just arrived.
    Arrived,
}

/// Runs `write` without recording what it writes.
pub(crate) fn muted<T>(
    conn: &Connection,
    write: impl FnOnce() -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    // Only the outermost call unmutes.
    let muting = conn.execute("INSERT OR IGNORE INTO sync_mute (id) VALUES (0)", [])? > 0;
    let result = write();
    if muting {
        conn.execute("DELETE FROM sync_mute", [])?;
    }
    result
}

pub(crate) fn apply(
    conn: &Connection,
    config: &Config,
    scope: Scope<'_>,
    outcome: &mut SyncOutcome,
) -> Result<(), StorageError> {
    muted(conn, || {
        prepare(conn)?;
        let before = conn.total_changes();
        if config.sources && !matches!(scope, Scope::Arrived) {
            sources(conn, outcome)?;
        }
        if config.progress {
            tracks(conn)?;
            progress(conn, config, &scope, outcome)?;
        }
        if config.settings && !matches!(scope, Scope::Arrived) {
            settings(conn, outcome)?;
        }
        // A write-back of chosen records leaves the waiting files for the
        // guard to look up against all of them.
        if matches!(scope, Scope::Arrived | Scope::All) {
            conn.execute("DELETE FROM sync_arrived", [])?;
        }
        if conn.total_changes() > before {
            bump_revision(conn)?;
        }
        Ok(())
    })
}

/// Drops the records nothing here stands behind: files and titles not here,
/// other devices and kinds this version does not know. Deletions stay.
pub(crate) fn forget_unbacked(conn: &Connection, config: &Config) -> Result<(), StorageError> {
    prepare(conn)?;
    choose(conn, &Scope::All)?;
    targets(conn)?;
    let backed_source = "SELECT 1 FROM sources s
         WHERE COALESCE((SELECT new FROM temp.sync_alias WHERE old = s.uuid), s.uuid)
             = COALESCE((SELECT new FROM temp.sync_alias WHERE old = r.source_uuid),
                        r.source_uuid)";
    for sql in [
        "kind NOT IN ('source', 'progress', 'tracks', 'setting')".to_string(),
        "kind = 'progress' AND deleted = 0
         AND NOT EXISTS (SELECT 1 FROM temp.sync_target t WHERE t.name = r.name)"
            .to_string(),
        format!(
            "kind = 'source' AND deleted = 0
             AND NOT EXISTS (SELECT 1 FROM sources s WHERE s.uuid = r.source_uuid)
             AND NOT EXISTS ({backed_source})"
        ),
        format!(
            "kind = 'tracks' AND deleted = 0
             AND NOT EXISTS (SELECT 1 FROM movies m WHERE m.tmdb_id = r.movie_tmdb)
             AND NOT EXISTS (SELECT 1 FROM shows sh WHERE sh.tmdb_id = r.show_tmdb)
             AND NOT EXISTS ({backed_source})"
        ),
        "kind = 'setting' AND deleted = 0 AND NOT EXISTS (
             SELECT 1 FROM sync_settings s WHERE s.name = r.content ->> '$.name')"
            .to_string(),
    ] {
        conn.execute(&format!("DELETE FROM sync_records AS r WHERE {sql}"), [])?;
    }
    conn.execute(
        "DELETE FROM sync_devices WHERE device_id != ?1",
        [&config.device_id],
    )?;
    Ok(())
}

/// The tables one write-back works with.
fn prepare(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS sync_alias (old TEXT PRIMARY KEY, new TEXT NOT NULL);
         CREATE TEMP TABLE IF NOT EXISTS sync_apply (name TEXT PRIMARY KEY);
         CREATE TEMP TABLE IF NOT EXISTS sync_target (
             name TEXT NOT NULL, file_id INTEGER NOT NULL, exact INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS temp.idx_sync_target_name ON sync_target (name);
         CREATE INDEX IF NOT EXISTS temp.idx_sync_target_file ON sync_target (file_id);
         DELETE FROM temp.sync_alias;
         DELETE FROM temp.sync_apply;
         DELETE FROM temp.sync_target;",
    )?;
    let mut insert =
        conn.prepare_cached("INSERT INTO temp.sync_alias (old, new) VALUES (?1, ?2)")?;
    for (old, new) in merge::aliases(conn)? {
        insert.execute([old, new])?;
    }
    Ok(())
}

struct Row {
    id: u64,
    uuid: String,
    kind: String,
    name: String,
    address: String,
    options: String,
    sort_order: i64,
    removed: bool,
    credential_ref: Option<String>,
}

fn rows(conn: &Connection) -> Result<Vec<Row>, StorageError> {
    let mut statement = conn.prepare_cached(
        "SELECT id, uuid, kind, name, address, options, sort_order,
                removed_at_epoch_sec IS NOT NULL, credential_ref
         FROM sources ORDER BY id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(Row {
            id: row.get::<_, i64>(0)? as u64,
            uuid: row.get(1)?,
            kind: row.get(2)?,
            name: row.get(3)?,
            address: row.get(4)?,
            options: row.get(5)?,
            sort_order: row.get(6)?,
            removed: row.get(7)?,
            credential_ref: row.get(8)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn options_value(options: &str) -> Value {
    match serde_json::from_str(options) {
        Ok(value @ Value::Object(_)) => value,
        _ => Value::Object(Map::new()),
    }
}

/// What a live source record asks for, when this version can make it.
struct Wanted {
    uuid: String,
    kind: SourceKind,
    name: String,
    address: String,
    options: Value,
    sort_order: i64,
    password: bool,
    folders: Vec<LibraryFolderRule>,
    pinned: Vec<(String, i64)>,
}

fn folder_kind(value: &str) -> Option<FolderKind> {
    [FolderKind::Auto, FolderKind::Movie, FolderKind::Show]
        .into_iter()
        .find(|kind| kind.as_str() == value)
}

fn wanted(map: &Map<String, Value>) -> Option<Wanted> {
    let kind = source_kind_from_str(record::text(map, "type")?)?;
    let address = record::text(map, "address")?.to_string();
    let options = map
        .get("options")
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    if kind == SourceKind::Local
        || validate_source_parts(kind, &address, &options.to_string()).is_err()
    {
        return None;
    }
    let entries = |key: &str| {
        map.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
    };
    let path = |entry: &Map<String, Value>| {
        crate::util::normalize_folder_path(record::text(entry, "path")?).ok()
    };
    let folders = entries("folders")
        .filter_map(|entry| {
            Some(LibraryFolderRule {
                path: path(entry)?,
                included: entry.get("included")?.as_bool()?,
                kind: folder_kind(record::text(entry, "kind")?)?,
            })
        })
        .collect();
    let mut pinned: Vec<(String, i64)> = entries("pinned")
        .filter_map(|entry| Some((path(entry)?, record::number(entry, "order")?)))
        .collect();
    pinned.sort();
    Some(Wanted {
        uuid: record::text(map, "uuid")?.to_string(),
        kind,
        name: record::text(map, "name").unwrap_or_default().to_string(),
        address,
        options,
        sort_order: record::number(map, "sort_order").unwrap_or(0),
        password: map
            .get("password")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        folders,
        pinned,
    })
}

fn sources(conn: &Connection, outcome: &mut SyncOutcome) -> Result<(), StorageError> {
    let records: Vec<(Held, Map<String, Value>)> = record::load_kind(conn, SOURCE)?
        .into_iter()
        .map(|held| {
            let map = record::object(&held.record.content);
            (held, map)
        })
        .collect();
    if records.is_empty() {
        return Ok(());
    }
    let aliases = merge::aliases(conn)?;
    // A retired source becomes the one that stays, or goes when that is here.
    for (old, new) in &aliases {
        let local = rows(conn)?;
        let Some(row) = local.iter().find(|row| &row.uuid == old) else {
            continue;
        };
        if local.iter().any(|row| &row.uuid == new) {
            if !row.removed {
                outcome.sources_removed.push(row.id);
            }
        } else {
            conn.execute(
                "UPDATE sources SET uuid = ?1 WHERE id = ?2",
                params![new, row.id as i64],
            )?;
        }
    }
    for (held, map) in &records {
        if map.contains_key("replaced_by") {
            continue;
        }
        let local = rows(conn)?;
        let uuid = record::text(map, "uuid").unwrap_or_default();
        let row = local.iter().find(|row| row.uuid == uuid);
        if held.record.deleted {
            // The caller removes it the way the user would.
            if let Some(row) = row.filter(|row| !row.removed) {
                outcome.sources_removed.push(row.id);
            }
            continue;
        }
        let Some(wanted) = wanted(map) else {
            continue;
        };
        let kind = source_kind_str(wanted.kind);
        match row.or_else(|| {
            // Removed here under another uuid and added again elsewhere.
            local
                .iter()
                .find(|row| row.removed && row.kind == kind && row.address == wanted.address)
        }) {
            Some(row) => update(conn, row, &wanted, outcome)?,
            None => {
                let taken = local
                    .iter()
                    .any(|row| row.kind == kind && row.address == wanted.address);
                if !taken {
                    insert(conn, &wanted, outcome)?;
                }
            }
        }
    }
    Ok(())
}

fn credential_ref(uuid: &str) -> String {
    format!("sync-{uuid}")
}

fn insert(
    conn: &Connection,
    wanted: &Wanted,
    outcome: &mut SyncOutcome,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO sources
             (uuid, kind, name, address, options, credential_ref, sort_order,
              created_at_epoch_sec)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            wanted.uuid,
            source_kind_str(wanted.kind),
            wanted.name,
            wanted.address,
            wanted.options.to_string(),
            wanted.password.then(|| credential_ref(&wanted.uuid)),
            wanted.sort_order,
            now_ms(conn)? / 1000,
        ],
    )?;
    let id = conn.last_insert_rowid() as u64;
    crate::folders::replace_rules(conn, id, &wanted.folders)?;
    pins(conn, id, &wanted.pinned)?;
    outcome.sources_added.push(id);
    Ok(())
}

fn update(
    conn: &Connection,
    row: &Row,
    wanted: &Wanted,
    outcome: &mut SyncOutcome,
) -> Result<(), StorageError> {
    let credential = match &row.credential_ref {
        Some(reference) => Some(reference.clone()),
        None => wanted.password.then(|| credential_ref(&wanted.uuid)),
    };
    let connection = row.kind != source_kind_str(wanted.kind)
        || row.address != wanted.address
        || options_value(&row.options) != wanted.options
        || row.credential_ref != credential;
    let changed = connection
        || row.removed
        || row.uuid != wanted.uuid
        || row.name != wanted.name
        || row.sort_order != wanted.sort_order;
    if changed {
        conn.execute(
            "UPDATE sources SET uuid = ?1, kind = ?2, name = ?3, address = ?4, options = ?5,
                 credential_ref = ?6, sort_order = ?7, removed_at_epoch_sec = NULL,
                 available = CASE WHEN removed_at_epoch_sec IS NULL THEN available ELSE 1 END
             WHERE id = ?8",
            params![
                wanted.uuid,
                source_kind_str(wanted.kind),
                wanted.name,
                wanted.address,
                if options_value(&row.options) == wanted.options {
                    row.options.clone()
                } else {
                    wanted.options.to_string()
                },
                credential,
                wanted.sort_order,
                row.id as i64,
            ],
        )?;
    }
    let folders = crate::folders::replace_rules(conn, row.id, &wanted.folders)?;
    let pinned = pins(conn, row.id, &wanted.pinned)?;
    if row.uuid != wanted.uuid {
        requeue(conn, row.id)?;
    }
    if row.removed {
        outcome.sources_added.push(row.id);
    } else if changed || folders || pinned {
        outcome.sources_changed.push(row.id);
    }
    Ok(())
}

/// A row taken over under another uuid keeps its progress and folder choices,
/// which the records know only by the old one.
fn requeue(conn: &Connection, source_id: u64) -> Result<(), StorageError> {
    conn.execute(
        &format!(
            "INSERT OR IGNORE INTO sync_dirty (kind, key, changed_ms, fresh)
             SELECT {KIND_TRACKS}, scope_id || char(31) || slot, changed_ms, 0
             FROM track_choices WHERE source_id = ?1"
        ),
        [source_id as i64],
    )?;
    conn.execute(
        &format!(
            "INSERT OR IGNORE INTO sync_dirty (kind, key, changed_ms, fresh)
             SELECT {KIND_PROGRESS}, CAST(play_states.file_id AS TEXT), {CHANGED}, 0
             FROM play_states JOIN files f ON f.id = play_states.file_id
             WHERE f.source_id = ?1"
        ),
        [source_id as i64],
    )?;
    Ok(())
}

fn pins(conn: &Connection, source_id: u64, wanted: &[(String, i64)]) -> Result<bool, StorageError> {
    let held: Vec<(String, i64)> = {
        let mut statement = conn.prepare_cached(
            "SELECT path, sort_order FROM pinned_folders WHERE source_id = ?1
             ORDER BY path, sort_order",
        )?;
        let rows = statement.query_map([source_id as i64], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    if held == wanted {
        return Ok(false);
    }
    conn.execute(
        "DELETE FROM pinned_folders WHERE source_id = ?1",
        [source_id as i64],
    )?;
    for (path, order) in wanted {
        conn.execute(
            "INSERT OR REPLACE INTO pinned_folders (source_id, path, sort_order)
             VALUES (?1, ?2, ?3)",
            params![source_id as i64, path, order],
        )?;
    }
    Ok(true)
}

/// The same source whatever either side calls it.
const SAME_SOURCE: &str = "COALESCE((SELECT new FROM temp.sync_alias WHERE old = s.uuid), s.uuid)
     = COALESCE((SELECT new FROM temp.sync_alias WHERE old = r.source_uuid), r.source_uuid)";

fn choose(conn: &Connection, scope: &Scope<'_>) -> Result<(), StorageError> {
    match scope {
        Scope::All => {
            conn.execute(
                "INSERT INTO temp.sync_apply
                 SELECT name FROM sync_records WHERE kind = 'progress'",
                [],
            )?;
        }
        Scope::Names(names) => {
            let mut insert = conn.prepare_cached(
                "INSERT OR IGNORE INTO temp.sync_apply
                 SELECT name FROM sync_records WHERE name = ?1 AND kind = 'progress'",
            )?;
            for name in *names {
                insert.execute([name])?;
            }
        }
        Scope::Arrived => {
            for join in [
                format!(
                    "CROSS JOIN files f ON f.id = a.file_id
                     CROSS JOIN sync_records r ON r.path = f.locator AND r.kind = 'progress'
                     CROSS JOIN sources s ON s.id = f.source_id AND {SAME_SOURCE}"
                ),
                "CROSS JOIN movie_files mf ON mf.file_id = a.file_id
                 CROSS JOIN movies m ON m.id = mf.movie_id
                 CROSS JOIN sync_records r ON r.movie_tmdb = m.tmdb_id
                      AND r.part = COALESCE(mf.part, 0) AND r.kind = 'progress'"
                    .to_string(),
                "CROSS JOIN episode_files ef ON ef.file_id = a.file_id
                 CROSS JOIN episodes e ON e.id = ef.episode_id
                 CROSS JOIN shows sh ON sh.id = e.show_id
                 CROSS JOIN sync_records r ON r.show_tmdb = sh.tmdb_id
                      AND r.season = e.season_number AND r.episode = e.episode_number
                      AND r.kind = 'progress'"
                    .to_string(),
            ] {
                conn.execute(
                    &format!(
                        "INSERT OR IGNORE INTO temp.sync_apply
                         SELECT r.name FROM sync_arrived a {join}"
                    ),
                    [],
                )?;
            }
        }
    }
    Ok(())
}

/// Finds the files each chosen record is about.
fn targets(conn: &Connection) -> Result<(), StorageError> {
    let select = "INSERT INTO temp.sync_target (name, file_id, exact)
                  SELECT r.name, f.id, ";
    let chosen = "FROM temp.sync_apply x CROSS JOIN sync_records r ON r.name = x.name";
    let own = format!("s.kind NOT IN {SERVER_KINDS}");
    for sql in [
        format!(
            "{select} 1 {chosen}
             CROSS JOIN sources s ON {SAME_SOURCE}
             CROSS JOIN files f ON f.source_id = s.id AND f.locator = r.path
             WHERE {own}"
        ),
        format!(
            "{select} 0 {chosen}
             CROSS JOIN movies m ON m.tmdb_id = r.movie_tmdb
             CROSS JOIN movie_files mf ON mf.movie_id = m.id AND COALESCE(mf.part, 0) = r.part
             CROSS JOIN files f ON f.id = mf.file_id
             CROSS JOIN sources s ON s.id = f.source_id
             WHERE {own}"
        ),
        format!(
            "{select} 0 {chosen}
             CROSS JOIN shows sh ON sh.tmdb_id = r.show_tmdb
             CROSS JOIN episodes e ON e.show_id = sh.id AND e.season_number = r.season
                  AND e.episode_number = r.episode
             CROSS JOIN episode_files ef ON ef.episode_id = e.id
             CROSS JOIN files f ON f.id = ef.file_id
             CROSS JOIN sources s ON s.id = f.source_id
             WHERE {own}"
        ),
    ] {
        conn.execute(&sql, [])?;
    }
    Ok(())
}

/// When the row last changed, for rows older than that column too.
const CHANGED: &str = "CASE WHEN play_states.changed_ms = 0
     THEN play_states.updated_at_epoch_sec * 1000 ELSE play_states.changed_ms END";

fn progress(
    conn: &Connection,
    config: &Config,
    scope: &Scope<'_>,
    outcome: &mut SyncOutcome,
) -> Result<(), StorageError> {
    choose(conn, scope)?;
    let any: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM temp.sync_apply)", [], |row| {
        row.get(0)
    })?;
    if !any {
        return Ok(());
    }
    targets(conn)?;
    let removed = conn.execute(
        &format!(
            "DELETE FROM play_states
             WHERE file_id IN (SELECT file_id FROM temp.sync_target)
               AND EXISTS (SELECT 1 FROM temp.sync_target t
                           CROSS JOIN sync_records r ON r.name = t.name
                           WHERE t.file_id = play_states.file_id AND r.deleted = 1
                             AND r.modified_ms > {CHANGED})"
        ),
        [],
    )?;
    // One file of a record takes its state: the file it names, else the first.
    // A file two records reach takes the newer.
    let written = conn.execute(
        &format!(
            "WITH chosen AS (
                 SELECT name,
                        COALESCE(MIN(CASE WHEN exact THEN file_id END), MIN(file_id)) AS file_id
                 FROM temp.sync_target GROUP BY name
             ), ranked AS (
                 SELECT c.file_id, r.content, r.modified_ms, r.device_id,
                        ROW_NUMBER() OVER (
                            PARTITION BY c.file_id
                            ORDER BY r.modified_ms DESC, r.device_id DESC, r.name DESC) AS n
                 FROM chosen c CROSS JOIN sync_records r ON r.name = c.name
                 WHERE r.deleted = 0
             )
             INSERT INTO play_states
                 (file_id, position_ms, duration_ms, watched, last_played_at_epoch_sec,
                  updated_at_epoch_sec, from_device, changed_ms)
             SELECT file_id,
                    CASE WHEN COALESCE(content ->> '$.span', 1) = MAX(1,
                              (SELECT COUNT(*) FROM episode_files ef
                               WHERE ef.file_id = ranked.file_id))
                         THEN COALESCE(content ->> '$.position_ms', 0) ELSE 0 END,
                    COALESCE(content ->> '$.duration_ms', 0),
                    COALESCE(content ->> '$.watched', 0),
                    (content ->> '$.played_at_ms') / 1000,
                    modified_ms / 1000,
                    NULLIF(device_id, ?1),
                    modified_ms
             FROM ranked
             WHERE n = 1
               AND NOT EXISTS (SELECT 1 FROM temp.sync_target t
                               CROSS JOIN sync_records d ON d.name = t.name
                               WHERE t.file_id = ranked.file_id AND d.deleted = 1
                                 AND d.modified_ms > ranked.modified_ms)
             ON CONFLICT (file_id) DO UPDATE SET
                 position_ms = excluded.position_ms,
                 duration_ms = excluded.duration_ms,
                 watched = excluded.watched,
                 last_played_at_epoch_sec = excluded.last_played_at_epoch_sec,
                 updated_at_epoch_sec = excluded.updated_at_epoch_sec,
                 from_device = excluded.from_device,
                 changed_ms = excluded.changed_ms
             WHERE excluded.changed_ms > {CHANGED}"
        ),
        [&config.device_id],
    )?;
    // Marked unwatched: no other file of the title keeps it watched.
    let finished = format!(
        "play_states.duration_ms > 0
         AND play_states.position_ms * 100 >= play_states.duration_ms * {WATCHED_PERCENT}"
    );
    conn.execute(
        &format!(
            "UPDATE play_states SET
                 watched = 0,
                 position_ms = CASE WHEN {finished} THEN 0 ELSE position_ms END,
                 changed_ms = unwatched.at
             FROM (SELECT t.file_id AS id, MAX(r.modified_ms) AS at
                   FROM temp.sync_target t CROSS JOIN sync_records r ON r.name = t.name
                   WHERE r.deleted = 0 AND r.content ->> '$.watched' = 0
                   GROUP BY t.file_id) AS unwatched
             WHERE play_states.file_id = unwatched.id
               AND (play_states.watched != 0 OR ({finished}))
               AND unwatched.at > {CHANGED}"
        ),
        [],
    )?;
    let waiting: i64 = conn.query_row(
        "SELECT COUNT(*) FROM temp.sync_apply x
         CROSS JOIN sync_records r ON r.name = x.name
         WHERE r.deleted = 0
           AND NOT EXISTS (SELECT 1 FROM temp.sync_target t WHERE t.name = x.name)",
        [],
        |row| row.get(0),
    )?;
    outcome.progress_applied += (written + removed) as u32;
    outcome.progress_waiting += waiting as u32;
    Ok(())
}

fn tracks(conn: &Connection) -> Result<(), StorageError> {
    for held in record::load_kind(conn, TRACKS)? {
        let record = held.record;
        let map = record::object(&record.content);
        let Some(slot) = record::text(&map, "slot") else {
            continue;
        };
        let scopes: Vec<(String, Option<i64>)> = match record::text(&map, "scope") {
            Some(kind @ ("movie" | "show")) => {
                let table = if kind == "movie" { "movies" } else { "shows" };
                let mut statement =
                    conn.prepare_cached(&format!("SELECT id FROM {table} WHERE tmdb_id = ?1"))?;
                let rows = statement.query_map([record::number(&map, "tmdb")], |row| {
                    Ok((format!("{kind}:{}", row.get::<_, i64>(0)?), None))
                })?;
                rows.collect::<Result<_, _>>()?
            }
            Some("folder") => {
                let folder = record::text(&map, "folder").unwrap_or_default();
                let mut statement = conn.prepare_cached(
                    "SELECT s.id FROM sources s
                     WHERE s.kind != 'local'
                       AND COALESCE((SELECT new FROM temp.sync_alias WHERE old = s.uuid), s.uuid)
                           = COALESCE((SELECT new FROM temp.sync_alias WHERE old = ?1), ?1)",
                )?;
                let rows = statement.query_map([record::text(&map, "source")], |row| {
                    let id: i64 = row.get(0)?;
                    Ok((format!("folder:{id}:{folder}"), Some(id)))
                })?;
                rows.collect::<Result<_, _>>()?
            }
            _ => continue,
        };
        for (scope, source_id) in scopes {
            if record.deleted {
                conn.prepare_cached(
                    "DELETE FROM track_choices
                     WHERE scope_id = ?1 AND slot = ?2 AND changed_ms < ?3",
                )?
                .execute(params![scope, slot, record.modified_ms])?;
                continue;
            }
            let Some(choice) = map.get("choice") else {
                continue;
            };
            conn.prepare_cached(
                "INSERT INTO track_choices (scope_id, slot, choice, source_id, changed_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (scope_id, slot) DO UPDATE SET
                     choice = excluded.choice, changed_ms = excluded.changed_ms
                 WHERE excluded.changed_ms > track_choices.changed_ms",
            )?
            .execute(params![
                scope,
                slot,
                choice.to_string(),
                source_id,
                record.modified_ms
            ])?;
        }
    }
    Ok(())
}

fn settings(conn: &Connection, outcome: &mut SyncOutcome) -> Result<(), StorageError> {
    let mut wanted = BTreeMap::new();
    for held in record::load_kind(conn, SETTING)? {
        let map = record::object(&held.record.content);
        let Some(name) = record::text(&map, "name") else {
            continue;
        };
        let value = record::text(&map, "value").map(str::to_string);
        if held.record.deleted {
            wanted.insert(name.to_string(), None);
        } else if value.is_some() {
            wanted.insert(name.to_string(), value);
        }
    }
    for (name, value) in wanted {
        let held: Option<String> = conn
            .query_row(
                "SELECT value FROM sync_settings WHERE name = ?1",
                [&name],
                |row| row.get(0),
            )
            .optional()?;
        if held == value {
            continue;
        }
        match value {
            Some(value) => conn.execute(
                "INSERT INTO sync_settings (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = excluded.value",
                params![name, value],
            )?,
            None => conn.execute("DELETE FROM sync_settings WHERE name = ?1", [&name])?,
        };
        outcome.settings_changed.push(name);
    }
    Ok(())
}
