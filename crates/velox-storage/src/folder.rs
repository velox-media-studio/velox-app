use crate::quality::quality_from_row;
use crate::util::{file_name_of_locator, normalize_folder_path};
use crate::{StorageError, VeloxDatabase};
use rusqlite::params;
use velox_model::library::{FolderFile, PlayState};

pub(crate) const FOLDER_FILES_SQL: &str = "WITH folder_files AS (
        SELECT id, locator, in_library, duration_ms, probed, width, height, hdr_format,
               has_hdr10_plus, best_audio, best_audio_channels, frame_rate_milli,
               audio_channels
        FROM present_files
        WHERE source_id = ?1 AND folder = ?2
    ),
    first_episode AS (
        SELECT ff.id AS file_id, e.id AS episode_id, e.title AS episode_title,
               ROW_NUMBER() OVER (
                   PARTITION BY ff.id
                   ORDER BY e.season_number ASC, e.episode_number ASC, e.id ASC
               ) AS rn
        FROM folder_files ff
        JOIN episode_files ef ON ef.file_id = ff.id
        JOIN episodes e ON e.id = ef.episode_id
        WHERE ff.in_library != 0
    )
    SELECT ff.id, ff.locator,
           CASE WHEN ff.in_library != 0 THEN mf.movie_id ELSE NULL END,
           CASE WHEN ff.in_library != 0 THEN m.title ELSE NULL END,
           CASE WHEN ff.in_library != 0 AND mf.movie_id IS NULL THEN fe.episode_id ELSE NULL END,
           CASE WHEN ff.in_library != 0 AND mf.movie_id IS NULL THEN fe.episode_title ELSE NULL END,
           ps.position_ms, ps.duration_ms, ps.watched,
           ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec,
           ff.duration_ms,
           ff.probed, ff.width, ff.height, ff.hdr_format, ff.has_hdr10_plus,
           ff.best_audio, ff.best_audio_channels, ff.frame_rate_milli,
           ff.audio_channels,
           d.name, d.model
    FROM folder_files ff
    LEFT JOIN movie_files mf ON mf.file_id = ff.id
    LEFT JOIN movies m ON m.id = mf.movie_id
    LEFT JOIN first_episode fe ON fe.file_id = ff.id AND fe.rn = 1
    LEFT JOIN play_states ps ON ps.file_id = ff.id
    LEFT JOIN sync_devices d ON d.device_id = ps.from_device
    ORDER BY ff.locator ASC";

impl VeloxDatabase {
    /// Lists known files directly inside a folder for an active source.
    ///
    /// `folder` is a relative `/` path (empty string means the source root).
    /// Subfolders are excluded. Files outside the media library are shown as
    /// plain files without title/ownership, even if they were matched before.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_folder(
        &self,
        source_id: u64,
        folder: &str,
    ) -> Result<Vec<FolderFile>, StorageError> {
        let folder = normalize_folder_path(folder)?;
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(FOLDER_FILES_SQL)?;
        let rows = stmt.query_map(params![source_id as i64, folder], |row| {
            let file_id: i64 = row.get(0)?;
            let locator: String = row.get(1)?;
            let quality = quality_from_row(row, 12, file_name_of_locator(&locator))?;
            let movie_id = row.get::<_, Option<i64>>(2)?.map(|v| v as u64);
            let movie_title: Option<String> = row.get(3)?;
            let episode_id = row.get::<_, Option<i64>>(4)?.map(|v| v as u64);
            let episode_title: Option<String> = row.get(5)?;
            let position: Option<i64> = row.get(6)?;
            let duration: Option<i64> = row.get(7)?;
            let watched: Option<i64> = row.get(8)?;
            let last_played: Option<i64> = row.get(9)?;
            let updated: Option<i64> = row.get(10)?;
            let file_duration: Option<i64> = row.get(11)?;
            let duration_ms = duration.or(file_duration).map(|value| value.max(0) as u64);
            let from_device = crate::progress::played_on(row, 21)?;
            let progress = match (position, duration, watched, updated) {
                (Some(position), Some(duration), Some(watched), Some(updated)) => Some(PlayState {
                    file_id: file_id as u64,
                    position_ms: position.max(0) as u64,
                    duration_ms: duration.max(0) as u64,
                    watched: watched != 0,
                    last_played_at_epoch_sec: last_played,
                    updated_at_epoch_sec: updated,
                    from_device,
                }),
                _ => None,
            };
            Ok(FolderFile {
                file_id: file_id as u64,
                locator,
                movie_id,
                movie_title,
                episode_id,
                episode_title,
                progress,
                watched: false,
                duration_ms,
                quality,
            })
        })?;
        let mut results = Vec::new();
        for row in rows {
            let mut file = row?;
            file.watched = file
                .progress
                .as_ref()
                .is_some_and(|value| value.is_effectively_watched());
            results.push(file);
        }
        Ok(results)
    }
}
