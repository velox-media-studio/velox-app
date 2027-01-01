//! The tracks the user chose, per show, movie or folder, and the delays set
//! for single files.

use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, OptionalExtension};
use velox_model::tracks::{TrackChoice, TrackChoices, TrackScope, TrackSlot};

fn slot_name(slot: TrackSlot) -> &'static str {
    match slot {
        TrackSlot::Audio => "audio",
        TrackSlot::Subtitle => "subtitle",
        TrackSlot::SecondarySubtitle => "secondary",
    }
}

/// The black bars in a file's picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FileBars {
    /// Each side as a part, 0 to 1, of the upright picture.
    pub top: f64,
    pub bottom: f64,
    pub left: f64,
    pub right: f64,
    /// `x`, `y`, width and height of the source rectangle left, in pixels;
    /// all zero when nothing is cut.
    pub crop: [u32; 4],
}

impl VeloxDatabase {
    /// What a choice made while playing `file_id` applies to: the show of an
    /// episode, the movie, or else the folder of the file, which is where
    /// extras belong. `None` when the file is not recorded.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn track_scope(&self, file_id: u64) -> Result<Option<TrackScope>, StorageError> {
        let conn = self.read_conn()?;
        let id = file_id as i64;
        let show: Option<i64> = conn
            .query_row(
                "SELECT e.show_id FROM episode_files ef
                 JOIN episodes e ON e.id = ef.episode_id
                 WHERE ef.file_id = ?1 ORDER BY e.show_id LIMIT 1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(show) = show {
            return Ok(Some(TrackScope::Show(show as u64)));
        }
        let movie: Option<i64> = conn
            .query_row(
                "SELECT movie_id FROM movie_files
                 WHERE file_id = ?1 ORDER BY movie_id LIMIT 1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(movie) = movie {
            return Ok(Some(TrackScope::Movie(movie as u64)));
        }
        let folder = conn
            .query_row(
                "SELECT source_id, folder FROM files WHERE id = ?1",
                params![id],
                |row| {
                    Ok(TrackScope::Folder {
                        source_id: row.get::<_, i64>(0)? as u64,
                        folder: row.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(folder)
    }

    /// The choices kept for a scope. A row that cannot be read is left out.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn track_choices(&self, scope: &TrackScope) -> Result<TrackChoices, StorageError> {
        let conn = self.read_conn()?;
        let mut statement =
            conn.prepare("SELECT slot, choice FROM track_choices WHERE scope_id = ?1")?;
        let rows = statement.query_map(params![scope.key()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut choices = TrackChoices::default();
        for row in rows {
            let (name, json) = row?;
            let slot = [
                TrackSlot::Audio,
                TrackSlot::Subtitle,
                TrackSlot::SecondarySubtitle,
            ]
            .into_iter()
            .find(|slot| slot_name(*slot) == name);
            if let (Some(slot), Ok(choice)) = (slot, serde_json::from_str(&json)) {
                choices.set(slot, choice);
            }
        }
        Ok(choices)
    }

    /// Keeps a choice, replacing the one made before for the same selection.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn save_track_choice(
        &self,
        scope: &TrackScope,
        slot: TrackSlot,
        choice: &TrackChoice,
    ) -> Result<(), StorageError> {
        let json = serde_json::to_string(choice)
            .map_err(|error| StorageError::InvalidState(error.to_string()))?;
        let conn = self.write_conn()?;
        conn.execute(
            "INSERT INTO track_choices (scope_id, slot, choice, source_id)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(scope_id, slot) DO UPDATE SET choice = excluded.choice",
            params![
                scope.key(),
                slot_name(slot),
                json,
                scope.source_id().map(|id| id as i64),
            ],
        )?;
        Ok(())
    }

    /// Drops every choice kept for a scope.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn forget_track_choices(&self, scope: &TrackScope) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "DELETE FROM track_choices WHERE scope_id = ?1",
            params![scope.key()],
        )?;
        Ok(())
    }

    /// The black bars kept for a file.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn file_bars(&self, file_id: u64) -> Result<Option<FileBars>, StorageError> {
        let conn = self.read_conn()?;
        let bars = conn
            .query_row(
                "SELECT bar_top, bar_bottom, bar_left, bar_right,
                        crop_x, crop_y, crop_width, crop_height
                 FROM file_bars WHERE file_id = ?1",
                params![file_id as i64],
                |row| {
                    Ok(FileBars {
                        top: row.get(0)?,
                        bottom: row.get(1)?,
                        left: row.get(2)?,
                        right: row.get(3)?,
                        crop: [row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?],
                    })
                },
            )
            .optional()?;
        Ok(bars)
    }

    /// Keeps a file's black bars; nothing is kept for a file that is gone.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_file_bars(&self, file_id: u64, bars: &FileBars) -> Result<(), StorageError> {
        let [x, y, width, height] = bars.crop;
        self.write_conn()?.execute(
            "INSERT OR REPLACE INTO file_bars
             SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM files WHERE id = ?1",
            params![
                file_id as i64,
                bars.top,
                bars.bottom,
                bars.left,
                bars.right,
                x,
                y,
                width,
                height,
            ],
        )?;
        Ok(())
    }

    /// Audio and subtitle delay kept for a file, zero when there is none.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn file_delays(&self, file_id: u64) -> Result<(i64, i64), StorageError> {
        let conn = self.read_conn()?;
        let delays = conn
            .query_row(
                "SELECT audio_delay_ms, subtitle_delay_ms FROM file_delays
                 WHERE file_id = ?1",
                params![file_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(delays.unwrap_or_default())
    }

    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_file_audio_delay(&self, file_id: u64, delay_ms: i64) -> Result<(), StorageError> {
        self.set_file_delay("audio_delay_ms", file_id, delay_ms)
    }

    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_file_subtitle_delay(&self, file_id: u64, delay_ms: i64) -> Result<(), StorageError> {
        self.set_file_delay("subtitle_delay_ms", file_id, delay_ms)
    }

    /// A file with both delays at zero keeps no row.
    fn set_file_delay(
        &self,
        column: &'static str,
        file_id: u64,
        delay_ms: i64,
    ) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            &format!(
                "INSERT INTO file_delays (file_id, {column})
                 SELECT id, ?2 FROM files WHERE id = ?1
                 ON CONFLICT(file_id) DO UPDATE SET {column} = excluded.{column}"
            ),
            params![file_id as i64, delay_ms],
        )?;
        tx.execute(
            "DELETE FROM file_delays
             WHERE file_id = ?1 AND audio_delay_ms = 0 AND subtitle_delay_ms = 0",
            params![file_id as i64],
        )?;
        tx.commit()?;
        Ok(())
    }
}
