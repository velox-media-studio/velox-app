//! Badges of stored files: from the file header once it has been read, from
//! the file name until then.

use std::collections::HashMap;

use rusqlite::{Connection, Row};
use velox_model::library::{LibraryItem, MediaType};
use velox_model::quality::{AudioKind, QualityBadge, QualityFacts};
use velox_model::HdrFormat;

use crate::util::{file_name_of_locator, hdr_from_str};
use crate::{StorageError, VeloxDatabase};

/// The columns [`quality_from_row`] reads, in its order.
pub(crate) const QUALITY_COLUMNS: [&str; 9] = [
    "probed",
    "width",
    "height",
    "hdr_format",
    "has_hdr10_plus",
    "best_audio",
    "best_audio_channels",
    "frame_rate_milli",
    "audio_channels",
];

fn columns(table: &str) -> String {
    QUALITY_COLUMNS
        .map(|column| format!("{table}.{column}"))
        .join(", ")
}

/// What is known of a file from its record; `None` without a picture size or a
/// channel count, when the name is all there is.
///
/// A record can hold values without the header having been read here: they
/// came with a server's listing, or were kept when the schema changed. They
/// count, and the name fills in what they do not say.
pub(crate) fn quality_from_row(
    row: &Row<'_>,
    at: usize,
    file_name: &str,
) -> rusqlite::Result<Option<QualityFacts>> {
    let probed = row.get::<_, i64>(at)? == 1;
    let number = |offset| -> rusqlite::Result<Option<u32>> {
        Ok(row
            .get::<_, Option<i64>>(at + offset)?
            .and_then(|value| u32::try_from(value).ok()))
    };
    let mut facts = QualityFacts {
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
    if !probed {
        // Only a header read tells the best track apart from the default one.
        facts.audio_channels = facts.audio_channels.or(number(8)?);
    }
    if facts.width.is_none() && facts.audio_channels.is_none() {
        return Ok(None);
    }
    if !probed {
        let named = velox_metadata::quality_from_name(file_name);
        facts.width = facts.width.or(named.width);
        facts.height = facts.height.or(named.height);
        facts.hdr = facts.hdr.or(named.hdr);
        facts.best_audio = facts.best_audio.or(named.best_audio);
        facts.audio_channels = facts.audio_channels.or(named.audio_channels);
        facts.frame_rate_milli = facts.frame_rate_milli.or(named.frame_rate_milli);
        facts.has_hdr10_plus |=
            named.has_hdr10_plus && !matches!(facts.hdr, Some(HdrFormat::Sdr | HdrFormat::Hlg));
    }
    Ok(Some(facts))
}

fn badges_of(row: &Row<'_>, locator_at: usize) -> rusqlite::Result<Vec<QualityBadge>> {
    let locator: String = row.get(locator_at)?;
    let name = file_name_of_locator(&locator);
    let header = quality_from_row(row, locator_at + 1, name)?;
    Ok(velox_metadata::file_badges(name, header.as_ref()))
}

impl VeloxDatabase {
    /// The badges of one file, as its page shows them.
    ///
    /// Blocking: performs synchronous SQLite I/O.
    pub fn quality_badges(&self, file_id: u64) -> Result<Vec<QualityBadge>, StorageError> {
        let conn = self.read_conn()?;
        Ok(badges_by_file(&conn, &[file_id])?
            .remove(&file_id)
            .unwrap_or_default())
    }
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
