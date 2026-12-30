use crate::util::{invalid_column, validate_relative_path};
use crate::StorageError;
use rusqlite::{params, Connection};
use std::collections::HashMap;
use velox_model::library::{FileTrack, TrackKind};

fn kind_rank(kind: TrackKind) -> i64 {
    match kind {
        TrackKind::Video => 0,
        TrackKind::Audio => 1,
        TrackKind::Subtitle => 2,
    }
}

fn track_from_row(row: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<FileTrack> {
    let kind_raw: String = row.get(offset)?;
    let kind = TrackKind::from_db_str(&kind_raw)
        .ok_or_else(|| invalid_column(offset, format!("unknown track kind {kind_raw}")))?;
    Ok(FileTrack {
        kind,
        order: row.get::<_, i64>(offset + 1)?.max(0) as u32,
        stream_index: row.get::<_, i64>(offset + 2)?.max(0) as u32,
        language: row.get(offset + 3)?,
        title: row.get(offset + 4)?,
        codec: row.get(offset + 5)?,
        profile: row.get(offset + 6)?,
        channels: row
            .get::<_, Option<i64>>(offset + 7)?
            .map(|v| v.max(0) as u32),
        is_default: row.get::<_, i64>(offset + 8)? != 0,
        is_forced: row.get::<_, i64>(offset + 9)? != 0,
        is_external: row.get::<_, i64>(offset + 10)? != 0,
        external_path: row.get(offset + 11)?,
    })
}

const TRACK_COLUMNS: &str = "kind, ordering, stream_index, language, title, codec, profile, \
    channels, is_default, is_forced, is_external, external_path";

const TRACK_ORDER: &str = "ORDER BY CASE kind WHEN 'video' THEN 0 WHEN 'audio' THEN 1 ELSE 2 END, \
    ordering ASC, stream_index ASC";

pub(crate) fn validate_tracks(tracks: &[FileTrack]) -> Result<(), StorageError> {
    for track in tracks {
        if let Some(path) = &track.external_path {
            validate_relative_path(path, false)?;
        }
    }
    Ok(())
}

pub(crate) fn canonical_tracks(tracks: &[FileTrack]) -> Vec<FileTrack> {
    let mut sorted: Vec<FileTrack> = tracks.to_vec();
    sorted.sort_by_key(|track| (kind_rank(track.kind), track.order, track.stream_index));
    sorted
}

pub(crate) fn replace_tracks_on(
    conn: &Connection,
    file_id: u64,
    tracks: &[FileTrack],
) -> Result<(), StorageError> {
    validate_tracks(tracks)?;
    conn.execute(
        "DELETE FROM file_tracks WHERE file_id = ?1",
        params![file_id as i64],
    )?;
    let sorted = canonical_tracks(tracks);
    let mut stmt = conn.prepare(
        "INSERT OR REPLACE INTO file_tracks (
            file_id, kind, ordering, stream_index, language, title, codec, profile,
            channels, is_default, is_forced, is_external, external_path
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?;
    for track in &sorted {
        stmt.execute(params![
            file_id as i64,
            track.kind.as_str(),
            track.order as i64,
            track.stream_index as i64,
            track.language,
            track.title,
            track.codec,
            track.profile,
            track.channels.map(|v| v as i64),
            track.is_default as i64,
            track.is_forced as i64,
            track.is_external as i64,
            track.external_path,
        ])?;
    }
    Ok(())
}

pub(crate) fn load_tracks(conn: &Connection, file_id: u64) -> Result<Vec<FileTrack>, StorageError> {
    let sql = format!("SELECT {TRACK_COLUMNS} FROM file_tracks WHERE file_id = ?1 {TRACK_ORDER}");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![file_id as i64], |row| track_from_row(row, 0))?;
    let mut tracks = Vec::new();
    for row in rows {
        tracks.push(row?);
    }
    Ok(tracks)
}

pub(crate) fn load_tracks_for_files(
    conn: &Connection,
    file_ids: &[u64],
) -> Result<HashMap<u64, Vec<FileTrack>>, StorageError> {
    let mut result: HashMap<u64, Vec<FileTrack>> = HashMap::new();
    if file_ids.is_empty() {
        return Ok(result);
    }
    let placeholders = (1..=file_ids.len())
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT file_id, {TRACK_COLUMNS} FROM file_tracks
         WHERE file_id IN ({placeholders})
         ORDER BY file_id ASC,
                  CASE kind WHEN 'video' THEN 0 WHEN 'audio' THEN 1 ELSE 2 END,
                  ordering ASC, stream_index ASC"
    );
    let values: Vec<rusqlite::types::Value> = file_ids
        .iter()
        .map(|id| rusqlite::types::Value::Integer(*id as i64))
        .collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |row| {
        let file_id: i64 = row.get(0)?;
        let track = track_from_row(row, 1)?;
        Ok((file_id as u64, track))
    })?;
    for row in rows {
        let (file_id, track) = row?;
        result.entry(file_id).or_default().push(track);
    }
    Ok(result)
}
