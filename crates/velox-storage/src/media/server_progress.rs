//! What the progress sync reads and writes. `server_play_states` holds the
//! state last seen on the server and how many changes made here are unsent.

use super::server::ServerPlayed;
use super::*;
use rusqlite::{Connection, Params};

/// One file of a media server source, with both sides of its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerProgressRow {
    pub file_id: u64,
    pub locator: String,
    pub missing: bool,
    pub local: Option<LocalPlayed>,
    /// `None` until the server has been heard from about this file.
    pub seen: Option<ServerPlayed>,
    /// Unsent changes.
    pub dirty: u64,
    pub changed_at_epoch_sec: i64,
}

/// The state on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalPlayed {
    pub position_ms: u64,
    pub watched: bool,
    pub last_played_at_epoch_sec: Option<i64>,
    pub updated_at_epoch_sec: i64,
    /// 0 when not known.
    pub duration_ms: u64,
}

/// The server's answer about one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStateWrite {
    /// Every file of the item, with the unsent changes counted when it was
    /// read. A file changed since then keeps its mark.
    pub files: Vec<(u64, u64)>,
    pub server: ServerPlayed,
    /// The file that takes the server's state, when this side follows it.
    pub apply_to: Option<u64>,
}

fn progress_rows(
    conn: &Connection,
    filter: &str,
    values: impl Params,
) -> Result<Vec<ServerProgressRow>, StorageError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT f.id, f.locator, f.missing_since_epoch_sec IS NOT NULL,
                l.position_ms, l.watched, l.last_played_at_epoch_sec,
                l.updated_at_epoch_sec,
                p.seen, p.position_ms, p.watched, p.last_played_at_epoch_sec,
                p.dirty, p.changed_at_epoch_sec, l.duration_ms
         FROM files f
         LEFT JOIN play_states l ON l.file_id = f.id
         LEFT JOIN server_play_states p ON p.file_id = f.id
         WHERE {filter}"
    ))?;
    let rows = stmt.query_map(values, |row| {
        let local = match row.get::<_, Option<i64>>(3)? {
            Some(position) => Some(LocalPlayed {
                position_ms: position.max(0) as u64,
                watched: row.get(4)?,
                last_played_at_epoch_sec: row.get(5)?,
                updated_at_epoch_sec: row.get(6)?,
                duration_ms: row.get::<_, Option<i64>>(13)?.unwrap_or(0).max(0) as u64,
            }),
            None => None,
        };
        let seen = match row.get::<_, Option<bool>>(7)? {
            Some(true) => Some(ServerPlayed {
                position_ms: row.get::<_, i64>(8)?.max(0) as u64,
                watched: row.get(9)?,
                last_played_at_epoch_sec: row.get(10)?,
            }),
            _ => None,
        };
        Ok(ServerProgressRow {
            file_id: row.get::<_, i64>(0)? as u64,
            locator: row.get(1)?,
            missing: row.get(2)?,
            local,
            seen,
            dirty: row.get::<_, Option<i64>>(11)?.unwrap_or(0).max(0) as u64,
            changed_at_epoch_sec: row.get::<_, Option<i64>>(12)?.unwrap_or(0),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

impl VeloxDatabase {
    /// Whether a source has a change the server has not been told about.
    pub fn has_unsent_progress(&self, source_id: u64) -> Result<bool, StorageError> {
        let conn = self.read_conn()?;
        Ok(conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM server_play_states p
                 JOIN files f ON f.id = p.file_id
                 WHERE f.source_id = ?1 AND p.dirty > 0)",
            params![source_id as i64],
            |row| row.get(0),
        )?)
    }

    /// Every file of a source, with the states of both sides.
    pub fn server_progress(&self, source_id: u64) -> Result<Vec<ServerProgressRow>, StorageError> {
        let conn = self.read_conn()?;
        progress_rows(
            &conn,
            "f.source_id = ?1 ORDER BY f.id",
            params![source_id as i64],
        )
    }

    /// The files of a source with a change the server has not been told about.
    pub fn unsent_server_progress(
        &self,
        source_id: u64,
    ) -> Result<Vec<ServerProgressRow>, StorageError> {
        let conn = self.read_conn()?;
        progress_rows(
            &conn,
            "f.id IN (SELECT file_id FROM server_play_states WHERE dirty > 0)
             AND +f.source_id = ?1 ORDER BY f.id",
            params![source_id as i64],
        )
    }

    /// The files of a source whose locator starts with `prefix`.
    pub fn server_progress_under(
        &self,
        source_id: u64,
        prefix: &str,
    ) -> Result<Vec<ServerProgressRow>, StorageError> {
        let conn = self.read_conn()?;
        progress_rows(
            &conn,
            "f.source_id = ?1 AND f.locator >= ?2 AND f.locator < ?3",
            params![source_id as i64, prefix, format!("{prefix}\u{10ffff}")],
        )
    }

    /// One file of a source.
    pub fn server_progress_of(
        &self,
        source_id: u64,
        file_id: u64,
    ) -> Result<Option<ServerProgressRow>, StorageError> {
        let conn = self.read_conn()?;
        Ok(progress_rows(
            &conn,
            "f.id = ?2 AND f.source_id = ?1",
            params![source_id as i64, file_id as i64],
        )?
        .pop())
    }

    /// Records what the server says, and follows it where asked to, unless the
    /// state changed here since it was read.
    pub fn write_server_states(
        &self,
        writes: &[ServerStateWrite],
        now: i64,
    ) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let mut followed = false;
        'items: for write in writes {
            let mut marks = Vec::with_capacity(write.files.len());
            for &(file_id, counted) in &write.files {
                let dirty: i64 = tx
                    .prepare_cached("SELECT dirty FROM server_play_states WHERE file_id = ?1")?
                    .query_row(params![file_id as i64], |row| row.get(0))
                    .optional()?
                    .unwrap_or(0);
                let changed_since = dirty.max(0) as u64 > counted;
                if changed_since && write.apply_to.is_some() {
                    continue 'items;
                }
                marks.push((file_id, if changed_since { dirty } else { 0 }));
            }
            if let Some(target) = write.apply_to {
                followed = true;
                let server = write.server;
                if !server.watched && server.position_ms == 0 {
                    for &(file_id, _) in &write.files {
                        tx.prepare_cached("DELETE FROM play_states WHERE file_id = ?1")?
                            .execute(params![file_id as i64])?;
                    }
                } else {
                    tx.prepare_cached(
                        "INSERT INTO play_states (
                            file_id, position_ms, duration_ms, watched,
                            last_played_at_epoch_sec, updated_at_epoch_sec
                         )
                         SELECT id, ?2, COALESCE(duration_ms, 0), ?3, ?4, ?5
                         FROM files WHERE id = ?1
                         ON CONFLICT (file_id) DO UPDATE SET
                            position_ms = excluded.position_ms,
                            watched = excluded.watched,
                            last_played_at_epoch_sec = COALESCE(
                                excluded.last_played_at_epoch_sec,
                                play_states.last_played_at_epoch_sec),
                            updated_at_epoch_sec = excluded.updated_at_epoch_sec,
                            from_device = NULL",
                    )?
                    .execute(params![
                        target as i64,
                        server.position_ms.min(i64::MAX as u64) as i64,
                        server.watched,
                        server.last_played_at_epoch_sec,
                        now,
                    ])?;
                }
            }
            for (file_id, dirty) in marks {
                tx.prepare_cached(
                    "INSERT INTO server_play_states
                        (file_id, position_ms, watched, last_played_at_epoch_sec, dirty, seen)
                     SELECT id, ?2, ?3, ?4, ?5, 1 FROM files WHERE id = ?1
                     ON CONFLICT (file_id) DO UPDATE SET
                        position_ms = excluded.position_ms, watched = excluded.watched,
                        last_played_at_epoch_sec = excluded.last_played_at_epoch_sec,
                        dirty = excluded.dirty, seen = 1",
                )?
                .execute(params![
                    file_id as i64,
                    write.server.position_ms.min(i64::MAX as u64) as i64,
                    write.server.watched,
                    write.server.last_played_at_epoch_sec,
                    dirty,
                ])?;
            }
        }
        if followed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        self.server_signal.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use velox_model::library::{SourceInput, SourceKind};

    /// `cargo test -p velox-storage --release -- --ignored --nocapture trigger_cost`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn trigger_cost() {
        let dir = std::env::temp_dir().join(format!("velox-trigger-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = VeloxDatabase::open(dir.join("library.db")).unwrap();
        let source = db
            .create_source(&SourceInput {
                kind: SourceKind::Local,
                name: "local".into(),
                address: "/media".into(),
                options: String::new(),
                credential_ref: None,
            })
            .unwrap();
        db.mark_paths_watched(source.id, &["a.mkv".to_string()], true)
            .unwrap();
        let file = 1;
        let run = |label: &str| {
            let mut times = Vec::new();
            for round in 0..5u64 {
                let started = Instant::now();
                for n in 0..2000u64 {
                    db.save_playing_position(file, round * 2000 + n, 10_000_000, n as i64)
                        .unwrap();
                }
                times.push(started.elapsed().as_micros() / 2000);
            }
            times.sort_unstable();
            println!("{label}: median {} us a save", times[2]);
        };
        run("with the triggers");
        db.write_conn()
            .unwrap()
            .execute_batch(
                "DROP TRIGGER trg_play_states_server_insert;
                 DROP TRIGGER trg_play_states_server_update;
                 DROP TRIGGER trg_play_states_server_delete;",
            )
            .unwrap();
        run("without");
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
