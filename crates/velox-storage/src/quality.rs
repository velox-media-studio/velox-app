//! Badges of stored files: from the file header once it has been read, from
//! the file name until then.

use std::collections::HashMap;

use rusqlite::{Connection, Row};
use velox_model::library::{LibraryItem, MediaType};
use velox_model::quality::{AudioKind, QualityBadge, QualityFacts};

use crate::util::{file_name_of_locator, hdr_from_str};
use crate::StorageError;

/// The columns [`quality_from_row`] reads, in its order.
pub(crate) const QUALITY_COLUMNS: [&str; 8] = [
    "probed",
    "width",
    "height",
    "hdr_format",
    "has_hdr10_plus",
    "best_audio",
    "best_audio_channels",
    "frame_rate_milli",
];

fn columns(table: &str) -> String {
    QUALITY_COLUMNS
        .map(|column| format!("{table}.{column}"))
        .join(", ")
}

/// `None` while the header has not been read, could not be, or told nothing
/// about picture or sound.
pub(crate) fn quality_from_row(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<QualityFacts>> {
    if row.get::<_, i64>(at)? != 1 {
        return Ok(None);
    }
    let number = |offset| -> rusqlite::Result<Option<u32>> {
        Ok(row
            .get::<_, Option<i64>>(at + offset)?
            .and_then(|value| u32::try_from(value).ok()))
    };
    let facts = QualityFacts {
        width: number(1)?,
        height: number(2)?,
        hdr: row
            .get::<_, Option<String>>(at + 3)?
            .as_deref()
            .and_then(hdr_from_str),
        has_hdr10_plus: row.get::<_, i64>(at + 4)? != 0,
        best_audio: row
            .get::<_, Option<String>>(at + 5)?
            .as_deref()
            .and_then(AudioKind::from_stored),
        audio_channels: number(6)?,
        frame_rate_milli: number(7)?,
    };
    Ok((facts.width.is_some() || facts.audio_channels.is_some()).then_some(facts))
}

fn badges_of(row: &Row<'_>, locator_at: usize) -> rusqlite::Result<Vec<QualityBadge>> {
    let locator: String = row.get(locator_at)?;
    let header = quality_from_row(row, locator_at + 1)?;
    Ok(velox_metadata::file_badges(
        file_name_of_locator(&locator),
        header.as_ref(),
    ))
}

fn id_list(ids: impl Iterator<Item = u64>) -> String {
    ids.map(|id| id.to_string()).collect::<Vec<_>>().join(",")
}

pub(crate) fn badges_by_file(
    conn: &Connection,
    file_ids: &[u64],
) -> Result<HashMap<u64, Vec<QualityBadge>>, StorageError> {
    if file_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT f.id, f.locator, {} FROM files f WHERE f.id IN ({})",
        columns("f"),
        id_list(file_ids.iter().copied())
    ))?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)? as u64, badges_of(row, 1)?))
    })?;
    rows.collect::<Result<_, _>>().map_err(Into::into)
}

/// Orders files by what their badges say: the sharper picture first, then the
/// better dynamic range. Smaller is better.
fn rank(badges: &[QualityBadge]) -> (QualityBadge, QualityBadge) {
    let none = QualityBadge::FrameRate { fps: u32::MAX };
    let first = |wanted: fn(QualityBadge) -> bool| {
        badges.iter().copied().find(|b| wanted(*b)).unwrap_or(none)
    };
    (
        first(QualityBadge::is_resolution),
        first(QualityBadge::is_dynamic_range),
    )
}

pub(crate) fn best_badges<'a>(
    files: impl Iterator<Item = &'a Vec<QualityBadge>>,
) -> Option<&'a Vec<QualityBadge>> {
    files.min_by_key(|badges| rank(badges))
}

/// Gives each card the poster badges of its best available file; for a show,
/// of the best one among all its episodes.
pub(crate) fn add_poster_badges(
    conn: &Connection,
    items: &mut [LibraryItem],
) -> Result<(), StorageError> {
    for (media_type, owner, from) in [
        (
            MediaType::Movie,
            "l.movie_id",
            "movie_files l CROSS JOIN library_files lf ON lf.id = l.file_id",
        ),
        (
            MediaType::Show,
            "e.show_id",
            "episodes e CROSS JOIN episode_files l ON l.episode_id = e.id
             CROSS JOIN library_files lf ON lf.id = l.file_id",
        ),
    ] {
        let ids = id_list(
            items
                .iter()
                .filter(|item| item.media_type == media_type)
                .map(|item| item.id),
        );
        if ids.is_empty() {
            continue;
        }
        let mut stmt = conn.prepare(&format!(
            "SELECT {owner}, lf.locator, {} FROM {from}
             CROSS JOIN sources s ON s.id = lf.source_id
             WHERE {owner} IN ({ids}) AND s.available != 0
             ORDER BY lf.id",
            columns("lf")
        ))?;
        let mut best: HashMap<u64, Vec<QualityBadge>> = HashMap::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get::<_, i64>(0)? as u64;
            let badges = badges_of(row, 1)?;
            match best.get_mut(&id) {
                Some(held) if rank(held) <= rank(&badges) => {}
                Some(held) => *held = badges,
                None => {
                    best.insert(id, badges);
                }
            }
        }
        for item in items
            .iter_mut()
            .filter(|item| item.media_type == media_type)
        {
            if let Some(badges) = best.get(&item.id) {
                item.badges = badges.iter().copied().filter(|b| b.on_poster()).collect();
            }
        }
    }
    Ok(())
}
