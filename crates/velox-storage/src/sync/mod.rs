//! What syncing between devices needs from the database: which rows changed,
//! the records that carry them, how two copies of a record merge, and how the
//! result is written back. Nothing here talks to a network; see
//! `docs/design/icloud-sync.md`.

mod apply;
mod collect;
mod merge;
mod record;
mod schema;
#[cfg(test)]
mod tests;

pub(crate) use schema::sql as schema_sql;

use crate::{StorageError, VeloxDatabase};
pub(crate) use apply::muted;
use apply::Scope;
use record::{Held, Record, DEVICE, PROGRESS, SETTING, SOURCE, TRACKS};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The names and revisions of the progress and choice records.
pub(crate) type Revisions = HashMap<String, i64>;

/// A record a change to the library wrote, to be taken back with it.
pub(crate) struct Written {
    name: String,
    before: Option<Held>,
    revision: i64,
    server_tag: Option<Vec<u8>>,
}

/// Puts what waits in the records now, not when the write connection is
/// released, and returns how they stand.
pub(crate) fn collect_waiting(conn: &Connection) -> Result<Revisions, StorageError> {
    collect::collect(conn, &config(conn)?)?;
    let mut statement = conn
        .prepare("SELECT name, revision FROM sync_records WHERE kind IN ('progress', 'tracks')")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The records that are new or different since `earlier`.
pub(crate) fn written_since(
    conn: &Connection,
    earlier: &Revisions,
) -> Result<Vec<String>, StorageError> {
    let now = collect_waiting(conn)?;
    Ok(now
        .into_iter()
        .filter(|(name, revision)| earlier.get(name) != Some(revision))
        .map(|(name, _)| name)
        .collect())
}

/// The named records as they are, ahead of a change that writes them.
pub(crate) fn before_change(
    conn: &Connection,
    names: Vec<String>,
) -> Result<Vec<(String, Option<Held>)>, StorageError> {
    names
        .into_iter()
        .map(|name| record::load(conn, &name).map(|held| (name, held)))
        .collect()
}

/// Notes what the change made of them.
pub(crate) fn after_change(
    conn: &Connection,
    before: Vec<(String, Option<Held>)>,
) -> Result<Vec<Written>, StorageError> {
    collect_waiting(conn)?;
    let mut written = Vec::new();
    for (name, before) in before {
        if let Some(after) = record::load(conn, &name)? {
            written.push(Written {
                name,
                before,
                revision: after.revision,
                server_tag: after.server_tag,
            });
        }
    }
    Ok(written)
}

/// Takes back the records of a change that have not been sent since.
pub(crate) fn take_back(conn: &Connection, written: &[Written]) -> Result<(), StorageError> {
    for one in written {
        let unsent = record::load(conn, &one.name)?.is_some_and(|now| {
            now.queued && now.revision == one.revision && now.server_tag == one.server_tag
        });
        if !unsent {
            continue;
        }
        match &one.before {
            Some(before) => record::put(conn, before)?,
            None => {
                conn.execute("DELETE FROM sync_records WHERE name = ?1", [&one.name])?;
            }
        }
    }
    Ok(())
}

/// A deletion is kept this long.
const DELETIONS_KEPT_MS: i64 = 180 * 24 * 60 * 60 * 1000;

/// A record to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRecord {
    pub name: String,
    pub kind: String,
    pub content: String,
    pub modified_ms: i64,
    pub device_id: String,
    pub deleted: bool,
    pub server_tag: Option<Vec<u8>>,
    /// Which state of the record this is; given back when it has been sent.
    pub revision: u64,
}

/// A record as the store has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRecord {
    pub name: String,
    pub kind: String,
    pub content: String,
    pub modified_ms: i64,
    pub device_id: String,
    pub deleted: bool,
    pub server_tag: Vec<u8>,
    /// When the store took it, by the store's clock.
    pub server_modified_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentRecord {
    pub name: String,
    pub revision: u64,
    pub server_tag: Vec<u8>,
    pub server_modified_ms: i64,
}

/// What taking records in did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncOutcome {
    /// Sources that are new here, or back after being removed.
    pub sources_added: Vec<u64>,
    /// Sources removed elsewhere, for the caller to remove with
    /// [`VeloxDatabase::remove_synced_source`].
    pub sources_removed: Vec<u64>,
    pub sources_changed: Vec<u64>,
    pub progress_applied: u32,
    /// Progress kept until its file is here.
    pub progress_waiting: u32,
    pub settings_changed: Vec<String>,
}

impl SyncOutcome {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncSwitches {
    pub sources: bool,
    /// Progress, watched marks and track choices.
    pub progress: bool,
    pub settings: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncDevice {
    pub device_id: String,
    pub name: String,
    pub model: String,
    pub last_sync_ms: i64,
    pub this_device: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSummary {
    pub sources: u32,
    pub titles_with_progress: u32,
    pub devices: Vec<SyncDevice>,
}

/// A source as its password is looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedCredential {
    pub source_id: u64,
    pub uuid: String,
    pub credential_ref: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncChange {
    /// Something new waits to be sent. `urgent` is false for the positions
    /// saved while playing.
    Queued { urgent: bool },
    /// Playback reached a point worth sending at once.
    Flush,
}

pub type SyncHook = Arc<dyn Fn(SyncChange) + Send + Sync>;

/// The state the database keeps for its sync listener.
#[derive(Default)]
pub(crate) struct SyncSignal {
    hook: Mutex<Option<SyncHook>>,
    /// The queue as last reported.
    seen: Mutex<(i64, i64)>,
    /// The write in progress is a position saved while playing.
    pub(crate) routine: std::sync::atomic::AtomicBool,
}

/// Queues the choices of a scope they were moved to, as old as they are.
pub(crate) fn requeue_tracks(conn: &Connection, scope: &str) -> Result<(), StorageError> {
    conn.execute(
        &format!(
            "INSERT OR IGNORE INTO sync_dirty (kind, key, changed_ms, fresh)
             SELECT {}, scope_id || char(31) || slot, changed_ms, 0
             FROM track_choices WHERE scope_id = ?1",
            schema::KIND_TRACKS
        ),
        [scope],
    )?;
    Ok(())
}

/// A change still queued for a file follows its state to another id.
pub(crate) fn move_queued_progress(
    conn: &Connection,
    from_file: u64,
    to_file: u64,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT OR REPLACE INTO sync_dirty (kind, key, changed_ms, fresh)
         SELECT kind, ?2, changed_ms, fresh FROM sync_dirty WHERE kind = ?3 AND key = ?1",
        params![
            from_file.to_string(),
            to_file.to_string(),
            schema::KIND_PROGRESS
        ],
    )?;
    Ok(())
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SyncSignal {
    /// Reads what a finished write left behind. The caller reports it after
    /// letting go of the connection.
    pub(crate) fn after_write(&self, conn: &Connection) -> Option<(SyncHook, SyncChange)> {
        let routine = self
            .routine
            .swap(false, std::sync::atomic::Ordering::Relaxed);
        let hook = locked(&self.hook).clone()?;
        self.note(conn)
            .then_some((hook, SyncChange::Queued { urgent: !routine }))
    }

    /// Takes note of the queue; true when it holds more than it did.
    fn note(&self, conn: &Connection) -> bool {
        let Ok(now) = conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(changed_ms), 0) FROM sync_dirty",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ) else {
            return false;
        };
        let mut seen: MutexGuard<'_, (i64, i64)> = locked(&self.seen);
        let more = now.0 > seen.0 || now.1 > seen.1;
        *seen = now;
        more
    }
}

#[derive(Clone)]
pub(crate) struct Config {
    pub device_id: String,
    pub device_name: String,
    pub device_model: String,
    pub joined: bool,
    pub device_due: bool,
    pub sources: bool,
    pub progress: bool,
    pub settings: bool,
}

fn config(conn: &Connection) -> Result<Config, StorageError> {
    Ok(conn.query_row(
        "SELECT device_id, device_name, device_model, joined, device_due,
                sync_sources, sync_progress, sync_settings
         FROM sync_config",
        [],
        |row| {
            Ok(Config {
                device_id: row.get(0)?,
                device_name: row.get(1)?,
                device_model: row.get(2)?,
                joined: row.get(3)?,
                device_due: row.get(4)?,
                sources: row.get(5)?,
                progress: row.get(6)?,
                settings: row.get(7)?,
            })
        },
    )?)
}

/// Makes records of what is queued, joins doubled sources and brings the rows
/// of records that turned out newer up to date.
fn settle(conn: &Connection, config: &Config) -> Result<SyncOutcome, StorageError> {
    let newer: BTreeSet<String> = collect::collect(conn, config)?.into_iter().collect();
    merge::dedupe_sources(conn)?;
    merge::rekey(conn)?;
    let mut outcome = SyncOutcome::default();
    if !newer.is_empty() {
        let only_progress = Config {
            sources: false,
            settings: false,
            ..config.clone()
        };
        apply::apply(conn, &only_progress, Scope::Names(&newer), &mut outcome)?;
    }
    Ok(outcome)
}

/// Writes back records that were waiting for files now here.
pub(crate) fn apply_arrivals(conn: &Connection) -> Result<(), StorageError> {
    let (arrived, new_files): (bool, bool) = conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM sync_arrived),
                    EXISTS (SELECT 1 FROM sync_records WHERE kind IN ('progress', 'tracks'))
                    AND COALESCE((SELECT MAX(id) FROM files), 0)
                        > (SELECT files_seen FROM sync_config)",
        )?
        .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    if !arrived && !new_files {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    if new_files {
        tx.execute(
            "INSERT OR IGNORE INTO sync_arrived (file_id)
             SELECT id FROM files WHERE id > (SELECT files_seen FROM sync_config)",
            [],
        )?;
        tx.execute(
            "UPDATE sync_config SET files_seen = (SELECT MAX(id) FROM files)",
            [],
        )?;
    }
    let config = config(&tx)?;
    // What changed here first has to be in the records.
    collect::collect(&tx, &config)?;
    let mut outcome = SyncOutcome::default();
    apply::apply(&tx, &config, Scope::Arrived, &mut outcome)?;
    tx.commit()?;
    Ok(())
}

fn sendable(config: &Config, kind: &str) -> bool {
    match kind {
        SOURCE => config.sources,
        PROGRESS | TRACKS => config.progress,
        SETTING => config.settings,
        DEVICE => true,
        _ => false,
    }
}

/// Queues this device's own record when there is a reason to send it.
fn queue_device(conn: &Connection, config: &Config) -> Result<(), StorageError> {
    if config.device_name.is_empty() {
        return Ok(());
    }
    let name = record::name_of(DEVICE, &config.device_id);
    let held = record::load(conn, &name)?;
    let due = match &held {
        Some(held) => {
            let map = record::object(&held.record.content);
            config.device_due
                || record::text(&map, "name") != Some(&config.device_name)
                || record::text(&map, "model") != Some(&config.device_model)
        }
        None => {
            config.device_due
                || conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM sync_records WHERE queued = 1)",
                    [],
                    |row| row.get(0),
                )?
        }
    };
    if !due {
        return Ok(());
    }
    let now = collect::now_ms(conn)?;
    let content = record::canonical(&json!({
        "v": record::VERSION,
        "device_id": config.device_id,
        "name": config.device_name,
        "model": config.device_model,
        "last_sync_ms": now,
    }));
    let next = Record {
        name,
        kind: DEVICE.to_string(),
        content,
        modified_ms: now,
        device_id: config.device_id.clone(),
        deleted: false,
    };
    record::queue(conn, held.as_ref(), next)?;
    conn.execute(
        "INSERT OR REPLACE INTO sync_devices (device_id, name, model, last_sync_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            config.device_id,
            config.device_name,
            config.device_model,
            now
        ],
    )?;
    conn.execute("UPDATE sync_config SET device_due = 0", [])?;
    Ok(())
}

fn outgoing(held: Held) -> SyncRecord {
    SyncRecord {
        name: held.record.name,
        kind: held.record.kind,
        content: held.record.content,
        modified_ms: held.record.modified_ms,
        device_id: held.record.device_id,
        deleted: held.record.deleted,
        server_tag: held.server_tag,
        revision: held.revision as u64,
    }
}

impl VeloxDatabase {
    fn sync_write<T>(
        &self,
        work: impl FnOnce(&Connection, &Config) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let conn = self.write_conn()?;
        let tx = conn.unchecked_transaction()?;
        let config = config(&tx)?;
        let result = work(&tx, &config)?;
        tx.commit()?;
        Ok(result)
    }

    /// Names the listener told about changes made from now on. What already
    /// waits is not reported; ask [`Self::sync_has_pending`].
    pub fn set_sync_hook(&self, hook: Option<SyncHook>) {
        let conn = hook.is_some().then(|| self.write_conn());
        if let Some(Ok(conn)) = &conn {
            self.sync_signal.note(conn);
        }
        *locked(&self.sync_signal.hook) = hook;
    }

    /// Reports that playback paused, closed or finished.
    pub fn sync_flush(&self) {
        let hook = locked(&self.sync_signal.hook).clone();
        if let Some(hook) = hook {
            hook(SyncChange::Flush);
        }
    }

    pub fn sync_set_device(&self, name: &str, model: &str) -> Result<(), StorageError> {
        self.sync_write(|conn, _| {
            conn.execute(
                "UPDATE sync_config SET device_name = ?1, device_model = ?2",
                [name, model],
            )?;
            Ok(())
        })
    }

    /// The names of the records to send, sources first. The outcome holds what
    /// changed here because a queued row turned out older than its record.
    pub fn sync_pending_names(&self) -> Result<Vec<String>, StorageError> {
        self.sync_write(|conn, config| {
            settle(conn, config)?;
            queue_device(conn, config)?;
            let mut statement = conn.prepare(
                "SELECT name, kind FROM sync_records WHERE queued = 1
                 ORDER BY CASE kind WHEN 'source' THEN 0 WHEN 'setting' THEN 1
                                    WHEN 'device' THEN 3 ELSE 2 END,
                          modified_ms DESC, name",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut names = Vec::new();
            for row in rows {
                let (name, kind) = row?;
                if sendable(config, &kind) {
                    names.push(name);
                }
            }
            Ok(names)
        })
    }

    /// Whether anything waits to be sent.
    pub fn sync_has_pending(&self) -> Result<bool, StorageError> {
        let conn = self.read_conn()?;
        let config = config(&conn)?;
        Ok(conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_dirty)
                 OR EXISTS (SELECT 1 FROM sync_records WHERE queued = 1
                            AND CASE kind WHEN 'source' THEN ?1
                                          WHEN 'progress' THEN ?2
                                          WHEN 'tracks' THEN ?2
                                          WHEN 'setting' THEN ?3
                                          ELSE 1 END)",
            params![config.sources, config.progress, config.settings],
            |row| row.get(0),
        )?)
    }

    /// Sources removed on another device that are still here, should the
    /// removal an earlier outcome asked for not have happened.
    pub fn sync_pending_removals(&self) -> Result<Vec<u64>, StorageError> {
        self.sync_write(|conn, config| {
            // Edits made here go into their records first, or the records
            // would be written over them.
            settle(conn, config)?;
            let mut statement =
                conn.prepare("SELECT name FROM sync_records WHERE kind = 'source'")?;
            let names: BTreeSet<String> = statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            let mut outcome = SyncOutcome::default();
            if !names.is_empty() {
                apply::apply(conn, config, Scope::Names(&names), &mut outcome)?;
            }
            Ok(outcome.sources_removed)
        })
    }

    pub fn sync_record(&self, name: &str) -> Result<Option<SyncRecord>, StorageError> {
        self.sync_write(|conn, _| Ok(record::load(conn, name)?.map(outgoing)))
    }

    /// The store took these.
    pub fn sync_sent(&self, sent: &[SentRecord]) -> Result<(), StorageError> {
        self.sync_write(|conn, _| {
            for one in sent {
                let Some(mut held) = record::load(conn, &one.name)? else {
                    continue;
                };
                held.server_tag = Some(one.server_tag.clone());
                held.server_ms = Some(one.server_modified_ms);
                if held.revision as u64 == one.revision {
                    held.queued = false;
                    let clamped = merge::clamp(held.record.modified_ms, one.server_modified_ms);
                    if clamped != held.record.modified_ms {
                        collect::restamp(conn, held.record.modified_ms, clamped)?;
                        held.record.modified_ms = clamped;
                    }
                }
                record::put(conn, &held)?;
                if held.record.kind != DEVICE {
                    conn.execute("UPDATE sync_config SET device_due = 1", [])?;
                }
            }
            Ok(())
        })
    }

    /// Takes in records of the store, new ones or ones that refused a write,
    /// and writes back what changed.
    pub fn sync_receive(&self, stored: Vec<StoredRecord>) -> Result<SyncOutcome, StorageError> {
        self.sync_write(|conn, config| {
            let mut names: BTreeSet<String> = collect::collect(conn, config)?.into_iter().collect();
            let data = stored.iter().any(|record| record.kind != DEVICE);
            for record in stored {
                names.insert(record.name.clone());
                merge::take(conn, config, record)?;
            }
            merge::dedupe_sources(conn)?;
            merge::rekey(conn)?;
            let mut outcome = SyncOutcome::default();
            apply::apply(conn, config, Scope::Names(&names), &mut outcome)?;
            if data {
                conn.execute("UPDATE sync_config SET device_due = 1", [])?;
            }
            Ok(outcome)
        })
    }

    /// The store no longer has these; they are sent anew.
    pub fn sync_missing_on_server(&self, names: &[String]) -> Result<(), StorageError> {
        self.sync_write(|conn, _| {
            let mut statement = conn.prepare(
                "UPDATE sync_records
                 SET server_tag = NULL, server_ms = NULL, queued = 1, revision = revision + 1
                 WHERE name = ?1",
            )?;
            for name in names {
                statement.execute([name])?;
            }
            Ok(())
        })
    }

    /// Everything the store had has been received once.
    pub fn sync_fetch_completed(&self) -> Result<(), StorageError> {
        self.sync_write(|conn, _| {
            conn.execute("UPDATE sync_config SET joined = 1", [])?;
            Ok(())
        })
    }

    pub fn sync_switches(&self) -> Result<SyncSwitches, StorageError> {
        self.sync_write(|_, config| {
            Ok(SyncSwitches {
                sources: config.sources,
                progress: config.progress,
                settings: config.settings,
            })
        })
    }

    /// Turning one on writes back what arrived while it was off.
    pub fn sync_set_switches(&self, switches: SyncSwitches) -> Result<SyncOutcome, StorageError> {
        self.sync_write(|conn, old| {
            let mut outcome = settle(conn, old)?;
            conn.execute(
                "UPDATE sync_config
                 SET sync_sources = ?1, sync_progress = ?2, sync_settings = ?3",
                params![switches.sources, switches.progress, switches.settings],
            )?;
            let turned_on = Config {
                sources: switches.sources && !old.sources,
                progress: (switches.progress && !old.progress)
                    // Progress may have waited for sources that come now.
                    || (switches.progress && switches.sources && !old.sources),
                settings: switches.settings && !old.settings,
                ..config(conn)?
            };
            apply::apply(conn, &turned_on, Scope::All, &mut outcome)?;
            Ok(outcome)
        })
    }

    /// Forgets what the store knows. Nothing local changes, and everything
    /// local is sent again.
    pub fn sync_reset(&self) -> Result<(), StorageError> {
        self.sync_write(|conn, config| {
            settle(conn, config)?;
            // What is only kept for others goes: files not here, other
            // devices and kinds this version does not know.
            apply::forget_unbacked(conn, config)?;
            conn.execute(
                "UPDATE sync_records
                 SET server_tag = NULL, server_ms = NULL, queued = 1, revision = revision + 1",
                [],
            )?;
            conn.execute("UPDATE sync_config SET joined = 0, device_due = 0", [])?;
            Ok(())
        })
    }

    pub fn sync_summary(&self) -> Result<SyncSummary, StorageError> {
        self.sync_write(|conn, config| {
            settle(conn, config)?;
            let sources: i64 = conn.query_row(
                "SELECT COUNT(*) FROM sync_records WHERE kind = 'source' AND deleted = 0",
                [],
                |row| row.get(0),
            )?;
            let titles: i64 = conn.query_row(
                "SELECT COUNT(DISTINCT CASE
                     WHEN movie_tmdb IS NOT NULL THEN 'm' || movie_tmdb
                     WHEN show_tmdb IS NOT NULL THEN 's' || show_tmdb
                     ELSE 'f' || name END)
                 FROM sync_records WHERE kind = 'progress' AND deleted = 0",
                [],
                |row| row.get(0),
            )?;
            let mut statement = conn.prepare(
                "SELECT device_id, name, model, last_sync_ms FROM sync_devices
                 ORDER BY last_sync_ms DESC, device_id",
            )?;
            let devices = statement
                .query_map([], |row| {
                    let device_id: String = row.get(0)?;
                    Ok(SyncDevice {
                        this_device: device_id == config.device_id,
                        device_id,
                        name: row.get(1)?,
                        model: row.get(2)?,
                        last_sync_ms: row.get(3)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            Ok(SyncSummary {
                sources: sources as u32,
                titles_with_progress: titles as u32,
                devices,
            })
        })
    }

    /// Every source that has a server to sign in to.
    pub fn sync_credentials(&self) -> Result<Vec<SyncedCredential>, StorageError> {
        let conn = self.read_conn()?;
        let mut statement = conn.prepare(
            "SELECT id, uuid, credential_ref FROM sources
             WHERE removed_at_epoch_sec IS NULL AND kind != 'local' ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(SyncedCredential {
                source_id: row.get::<_, i64>(0)? as u64,
                uuid: row.get(1)?,
                credential_ref: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stores a playback setting the app syncs; `None` takes it away.
    pub fn sync_set_setting(&self, name: &str, value: Option<&str>) -> Result<(), StorageError> {
        if name.is_empty() {
            return Err(StorageError::InvalidData(
                "setting name must not be empty".to_string(),
            ));
        }
        let conn = self.write_conn()?;
        let held: Option<String> = conn
            .query_row(
                "SELECT value FROM sync_settings WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .optional()?;
        if held.as_deref() == value {
            return Ok(());
        }
        match value {
            Some(value) => conn.execute(
                "INSERT INTO sync_settings (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = excluded.value",
                [name, value],
            )?,
            None => conn.execute("DELETE FROM sync_settings WHERE name = ?1", [name])?,
        };
        Ok(())
    }

    pub fn sync_settings(&self) -> Result<Vec<(String, String)>, StorageError> {
        let conn = self.read_conn()?;
        let mut statement = conn.prepare("SELECT name, value FROM sync_settings ORDER BY name")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Deletions old enough to take from the store.
    pub fn sync_expired_deletions(&self) -> Result<Vec<String>, StorageError> {
        self.sync_write(|conn, config| {
            settle(conn, config)?;
            let before = collect::now_ms(conn)? - DELETIONS_KEPT_MS;
            // One the store never had is simply dropped.
            conn.execute(
                "DELETE FROM sync_records
                 WHERE deleted = 1 AND modified_ms < ?1 AND server_tag IS NULL",
                [before],
            )?;
            let mut statement = conn.prepare(
                "SELECT name FROM sync_records
                 WHERE deleted = 1 AND modified_ms < ?1 ORDER BY name",
            )?;
            let rows = statement.query_map([before], |row| row.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Drops records the store no longer has.
    pub fn sync_forget(&self, names: &[String]) -> Result<(), StorageError> {
        self.sync_write(|conn, _| {
            let mut statement = conn.prepare("DELETE FROM sync_records WHERE name = ?1")?;
            for name in names {
                statement.execute([name])?;
            }
            Ok(())
        })
    }
}
