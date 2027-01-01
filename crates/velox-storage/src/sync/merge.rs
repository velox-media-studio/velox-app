//! Takes in what the store has, and joins what two devices made twice.

use super::record::{self, Held, Record, DEVICE, SETTING, SOURCE};
use super::{Config, StoredRecord};
use crate::StorageError;
use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// A time this far past the server's is a fast clock.
pub(crate) const FAST_CLOCK_MS: i64 = 5 * 60 * 1000;

pub(crate) fn clamp(modified_ms: i64, server_ms: i64) -> i64 {
    if modified_ms > server_ms + FAST_CLOCK_MS {
        server_ms
    } else {
        modified_ms
    }
}

/// Merges one record of the store into what is held.
pub(crate) fn take(
    conn: &Connection,
    config: &Config,
    stored: StoredRecord,
) -> Result<(), StorageError> {
    let incoming = Record {
        modified_ms: clamp(stored.modified_ms, stored.server_modified_ms),
        name: stored.name,
        kind: stored.kind,
        content: stored.content,
        device_id: stored.device_id,
        deleted: stored.deleted,
    };
    let previous = record::load(conn, &incoming.name)?;
    // An older copy of what is held already.
    if previous
        .as_ref()
        .is_some_and(|held| held.server_ms > Some(stored.server_modified_ms))
    {
        return Ok(());
    }
    let mut next = Held::new(incoming.clone());
    next.server_tag = Some(stored.server_tag);
    next.server_ms = Some(stored.server_modified_ms);
    let mut retired_by = None;
    if let Some(held) = previous {
        next.revision = held.revision;
        // Who joins takes the settings that are already there.
        let joining = !config.joined && incoming.kind == SETTING && held.server_tag.is_none();
        // A write of a fast clock coming back, its reply lost: the copy in
        // hand takes the time the others count it as.
        let echo = held.record.modified_ms > stored.server_modified_ms + FAST_CLOCK_MS
            && held.record.device_id == incoming.device_id
            && held.record.deleted == incoming.deleted
            && record::same_content(&held.record.content, &incoming.content);
        if echo {
            super::collect::restamp(conn, held.record.modified_ms, incoming.modified_ms)?;
        }
        let order = if joining || echo {
            Ordering::Greater
        } else {
            record::compare(&incoming, &held.record)
        };
        // A copy of a source that loses to its retirement still has folders
        // the source that stays may not have.
        let live_and_retired = |live: &Record, retired: &Record| {
            if live.deleted || record::replaced_by(live).is_some() {
                return None;
            }
            record::replaced_by(retired).map(|to| (live.clone(), to))
        };
        retired_by = live_and_retired(&held.record, &incoming)
            .or_else(|| live_and_retired(&incoming, &held.record));
        if order == Ordering::Less {
            next.record = held.record;
            next.queued = true;
            next.revision += 1;
        }
    }
    record::put(conn, &next)?;
    if next.record.kind == DEVICE {
        device(conn, &next.record)?;
    }
    if let Some((live, to)) = retired_by {
        fold(conn, &live, &to)?;
    }
    Ok(())
}

fn device(conn: &Connection, record: &Record) -> Result<(), StorageError> {
    let map = record::object(&record.content);
    conn.execute(
        "INSERT OR REPLACE INTO sync_devices (device_id, name, model, last_sync_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            record::text(&map, "device_id").unwrap_or(&record.device_id),
            record::text(&map, "name").unwrap_or_default(),
            record::text(&map, "model").unwrap_or_default(),
            record::number(&map, "last_sync_ms").unwrap_or(record.modified_ms),
        ],
    )?;
    Ok(())
}

/// The folder entries of both, by path; the later change wins.
fn union(left: Option<&Value>, right: Option<&Value>) -> Value {
    let mut entries: BTreeMap<String, Value> = BTreeMap::new();
    let all = [left, right]
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .flatten();
    for entry in all {
        let path = entry
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let rank = |entry: &Value| {
            (
                entry.get("t").and_then(Value::as_i64).unwrap_or(0),
                record::canonical(entry),
            )
        };
        match entries.get(path) {
            Some(held) if rank(held) >= rank(entry) => {}
            _ => {
                entries.insert(path.to_string(), entry.clone());
            }
        }
    }
    Value::Array(entries.into_values().collect())
}

/// `winner`'s content with the folders of both and the name, options and order
/// of the later change.
fn joined(winner: &Record, other: &Record) -> String {
    let mut content = record::object(&winner.content);
    let others = record::object(&other.content);
    if (other.modified_ms, &other.device_id) > (winner.modified_ms, &winner.device_id) {
        for key in ["name", "options", "sort_order", "password"] {
            if let Some(value) = others.get(key) {
                content.insert(key.into(), value.clone());
            }
        }
    }
    for key in ["folders", "pinned"] {
        let merged = union(content.get(key), others.get(key));
        content.insert(key.into(), merged);
    }
    record::canonical(&Value::Object(content))
}

/// Gives the source that stays what `live` has and it lacks.
fn join_into(conn: &Connection, winner: &Held, live: &Record) -> Result<Held, StorageError> {
    let content = joined(&winner.record, live);
    if winner.record.deleted || record::same_content(&winner.record.content, &content) {
        return Ok(winner.clone());
    }
    let later = if (live.modified_ms, &live.device_id)
        > (winner.record.modified_ms, &winner.record.device_id)
    {
        live
    } else {
        &winner.record
    };
    let next = Record {
        content,
        // Past both, so that it replaces them everywhere.
        modified_ms: later.modified_ms + 1,
        device_id: later.device_id.clone(),
        ..winner.record.clone()
    };
    record::queue(conn, Some(winner), next.clone())?;
    let mut held = winner.clone();
    held.record = next;
    held.queued = true;
    held.revision += 1;
    Ok(held)
}

fn fold(conn: &Connection, live: &Record, to: &str) -> Result<(), StorageError> {
    let name = record::name_of(SOURCE, to);
    if name == live.name {
        return Ok(());
    }
    match record::load(conn, &name)? {
        Some(winner) => {
            join_into(conn, &winner, live)?;
        }
        None => {
            // The source that stays has not arrived; this copy holds its
            // place and gives way to it.
            let mut content = record::object(&live.content);
            content.insert("uuid".into(), json!(to));
            let stand_in = Record {
                name,
                content: record::canonical(&Value::Object(content)),
                modified_ms: 0,
                ..live.clone()
            };
            record::queue(conn, None, stand_in)?;
        }
    }
    Ok(())
}

/// Where every retired source points, following chains to the end.
pub(crate) fn aliases(conn: &Connection) -> Result<BTreeMap<String, String>, StorageError> {
    let mut next = BTreeMap::new();
    for held in record::load_kind(conn, SOURCE)? {
        let map = record::object(&held.record.content);
        if let (Some(uuid), Some(to)) = (
            record::text(&map, "uuid"),
            record::text(&map, "replaced_by"),
        ) {
            next.insert(uuid.to_string(), to.to_string());
        }
    }
    Ok(next
        .keys()
        .map(|uuid| {
            // The smaller uuid stays, so a chain only goes down.
            let mut end = uuid;
            while let Some(to) = next.get(end).filter(|to| *to < end) {
                end = to;
            }
            (uuid.clone(), end.clone())
        })
        .collect())
}

/// Of the live sources with one kind and address, keeps the smallest uuid.
pub(crate) fn dedupe_sources(conn: &Connection) -> Result<(), StorageError> {
    let mut groups: BTreeMap<(String, String), Vec<(String, Held)>> = BTreeMap::new();
    for held in record::load_kind(conn, SOURCE)? {
        let map = record::object(&held.record.content);
        if held.record.deleted || map.contains_key("replaced_by") {
            continue;
        }
        let (Some(kind), Some(address), Some(uuid)) = (
            record::text(&map, "type"),
            record::text(&map, "address"),
            record::text(&map, "uuid"),
        ) else {
            continue;
        };
        groups
            .entry((kind.to_string(), address.to_string()))
            .or_default()
            .push((uuid.to_string(), held));
    }
    for ((kind, address), mut group) in groups {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| a.0.cmp(&b.0));
        let mut group = group.into_iter();
        let Some((winner_uuid, mut winner)) = group.next() else {
            continue;
        };
        for (uuid, loser) in group {
            winner = join_into(conn, &winner, &loser.record)?;
            let mut content = Map::new();
            content.insert("v".into(), json!(record::VERSION));
            content.insert("uuid".into(), json!(uuid));
            content.insert("type".into(), json!(kind));
            content.insert("address".into(), json!(address));
            content.insert("replaced_by".into(), json!(winner_uuid));
            let retired = Record {
                content: record::canonical(&Value::Object(content)),
                modified_ms: loser.record.modified_ms + 1,
                deleted: true,
                ..loser.record.clone()
            };
            record::queue(conn, Some(&loser), retired)?;
        }
    }
    Ok(())
}

/// Moves what is keyed by a retired source's paths to the source that stays.
/// Records about titles keep their names; they are found through the alias.
pub(crate) fn rekey(conn: &Connection) -> Result<(), StorageError> {
    for (old, new) in aliases(conn)? {
        let names: Vec<String> = {
            let mut statement = conn.prepare_cached(
                "SELECT name FROM sync_records
                 WHERE source_uuid = ?1 AND kind IN ('progress', 'tracks')",
            )?;
            let rows = statement.query_map([&old], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for name in names {
            let Some(held) = record::load(conn, &name)? else {
                continue;
            };
            let mut content = record::object(&held.record.content);
            let key = match record::text(&content, "scope") {
                Some("file") => {
                    let path = record::text(&content, "path").unwrap_or_default();
                    format!("file:{new}:{path}")
                }
                Some("folder") => {
                    let folder = record::text(&content, "folder").unwrap_or_default();
                    let slot = record::text(&content, "slot").unwrap_or_default();
                    format!("folder:{new}:{slot}:{folder}")
                }
                _ => continue,
            };
            content.insert("source".into(), json!(new));
            if let Some(file) = content.get_mut("file").and_then(Value::as_object_mut) {
                file.insert("source".into(), json!(new));
            }
            let moved = Record {
                name: record::name_of(&held.record.kind, &key),
                content: record::canonical(&Value::Object(content)),
                ..held.record.clone()
            };
            let there = record::load(conn, &moved.name)?;
            if there
                .as_ref()
                .is_none_or(|there| record::compare(&moved, &there.record).is_gt())
            {
                record::queue(conn, there.as_ref(), moved)?;
            }
            // Dealt with; the old name stays as the store has it.
            conn.execute(
                "UPDATE sync_records SET source_uuid = NULL WHERE name = ?1",
                [&name],
            )?;
        }
    }
    Ok(())
}
