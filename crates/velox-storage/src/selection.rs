//! Shared file selection and play-action resolution.
//!
//! Movies, episodes, next-up and continue watching all pick their file through
//! [`choose_file`] and derive their action through [`play_action_for`].

use crate::progress::resume_position_on;
use crate::{StorageError, VeloxDatabase};
use rusqlite::Connection;
use velox_model::library::{PlayAction, PlayActionKind, ResolutionBucket};
use velox_model::HdrFormat;

/// One playable library file considered for selection.
#[derive(Debug, Clone)]
pub(crate) struct FileCandidate {
    pub file_id: u64,
    pub available: bool,
    pub resolution: Option<ResolutionBucket>,
    pub hdr_format: Option<HdrFormat>,
    pub bit_rate_bps: Option<u64>,
    pub last_played_at: Option<i64>,
    pub updated_at: i64,
    pub duration_ms: Option<u64>,
}

pub(crate) fn resolution_rank(bucket: Option<ResolutionBucket>) -> u8 {
    match bucket {
        None => 0,
        Some(ResolutionBucket::Sd) => 1,
        Some(ResolutionBucket::Hd720) => 2,
        Some(ResolutionBucket::FullHd1080) => 3,
        Some(ResolutionBucket::Qhd1440) => 4,
        Some(ResolutionBucket::Uhd4k) => 5,
    }
}

pub(crate) fn hdr_rank(hdr: Option<HdrFormat>) -> u8 {
    match hdr {
        None => 0,
        Some(HdrFormat::Sdr) => 1,
        Some(HdrFormat::Hlg) => 2,
        Some(HdrFormat::Hdr10) => 3,
        Some(HdrFormat::Hdr10Plus) => 4,
        Some(HdrFormat::DolbyVision) => 5,
    }
}

/// Best available bitrate estimate: probed bitrate, otherwise size/duration.
pub(crate) fn effective_bit_rate(
    size_bytes: u64,
    duration_ms: Option<u64>,
    probed: Option<u64>,
) -> Option<u64> {
    if let Some(value) = probed.filter(|value| *value > 0) {
        return Some(value);
    }
    let duration = duration_ms.filter(|value| *value > 0)?;
    let bits = (size_bytes as u128).saturating_mul(8).saturating_mul(1000);
    let value = bits / (duration as u128);
    u64::try_from(value).ok()
}

fn recent_key(candidate: &FileCandidate) -> (i64, i64, u64) {
    (
        candidate.last_played_at.unwrap_or(i64::MIN),
        candidate.updated_at,
        candidate.file_id,
    )
}

fn quality_key(candidate: &FileCandidate) -> (u8, u8, u64, u64) {
    (
        resolution_rank(candidate.resolution),
        hdr_rank(candidate.hdr_format),
        candidate.bit_rate_bps.unwrap_or(0),
        candidate.file_id,
    )
}

fn is_played(candidate: &FileCandidate) -> bool {
    candidate.last_played_at.is_some()
}

/// Chooses one file from the candidates that are still in the media library.
///
/// Order: a recently played file whose source is online, otherwise the best
/// quality online file (resolution, HDR, bitrate), otherwise the most recently
/// played offline file, otherwise the best quality offline file. The caller
/// derives availability from the chosen candidate.
pub(crate) fn choose_file(candidates: &[FileCandidate]) -> Option<&FileCandidate> {
    if let Some(candidate) = candidates
        .iter()
        .filter(|candidate| candidate.available && is_played(candidate))
        .max_by_key(|candidate| recent_key(candidate))
    {
        return Some(candidate);
    }
    if let Some(candidate) = candidates
        .iter()
        .filter(|candidate| candidate.available)
        .max_by_key(|candidate| quality_key(candidate))
    {
        return Some(candidate);
    }
    if let Some(candidate) = candidates
        .iter()
        .filter(|candidate| is_played(candidate))
        .max_by_key(|candidate| recent_key(candidate))
    {
        return Some(candidate);
    }
    candidates
        .iter()
        .max_by_key(|candidate| quality_key(candidate))
}

/// Resolves the playback action for one selected file.
///
/// `resume_position_on` is always authoritative for the starting position.
/// When it returns `None` the action is Replay for watched media and Play
/// otherwise.
pub(crate) fn play_action_for(
    conn: &Connection,
    file_id: u64,
    available: bool,
    watched: bool,
) -> Result<PlayAction, StorageError> {
    let (kind, start_ms) = match resume_position_on(conn, file_id)? {
        Some(resume) => (PlayActionKind::Resume, resume.position_ms),
        None if watched => (PlayActionKind::Replay, 0),
        None => (PlayActionKind::Play, 0),
    };
    Ok(PlayAction {
        kind,
        file_id,
        start_ms,
        available,
    })
}

/// Loads the library files linked to one movie or episode.
fn load_file_candidates(
    conn: &Connection,
    links: &str,
    column: &str,
    id: u64,
) -> Result<Vec<FileCandidate>, StorageError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT lf.id, lf.width, lf.height, lf.hdr_format, lf.bit_rate_bps,
                lf.size_bytes, lf.duration_ms, s.available,
                ps.last_played_at_epoch_sec, ps.updated_at_epoch_sec
         FROM {links} l
         CROSS JOIN library_files lf ON lf.id = l.file_id
         JOIN sources s ON s.id = lf.source_id
         LEFT JOIN play_states ps ON ps.file_id = lf.id
         WHERE l.{column} = ?1
         ORDER BY lf.id ASC"
    ))?;
    let rows = stmt.query_map(rusqlite::params![id as i64], |row| {
        let width = row.get::<_, Option<i64>>(1)?.map(|v| v.max(0) as u32);
        let height = row.get::<_, Option<i64>>(2)?.map(|v| v.max(0) as u32);
        let hdr_raw: Option<String> = row.get(3)?;
        let hdr_format = hdr_raw.as_deref().and_then(crate::util::hdr_from_str);
        let probed = row
            .get::<_, Option<i64>>(4)?
            .filter(|v| *v > 0)
            .map(|v| v as u64);
        let size_bytes = row.get::<_, i64>(5)?.max(0) as u64;
        let duration_ms = row
            .get::<_, Option<i64>>(6)?
            .filter(|v| *v > 0)
            .map(|v| v as u64);
        let available = row.get::<_, i64>(7)? != 0;
        let last_played = row.get::<_, Option<i64>>(8)?;
        let updated = row.get::<_, Option<i64>>(9)?.unwrap_or(0);
        let bit_rate_bps = effective_bit_rate(size_bytes, duration_ms, probed);
        Ok(FileCandidate {
            file_id: row.get::<_, i64>(0)? as u64,
            available,
            resolution: velox_model::library::resolution_bucket(width, height),
            hdr_format,
            bit_rate_bps,
            last_played_at: last_played,
            updated_at: updated,
            duration_ms,
        })
    })?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

/// Loads library-file candidates for an episode with playback history.
pub(crate) fn load_episode_file_candidates(
    conn: &Connection,
    episode_id: u64,
) -> Result<Vec<FileCandidate>, StorageError> {
    load_file_candidates(conn, "episode_files", "episode_id", episode_id)
}

impl VeloxDatabase {
    /// Loads library-file candidates for a movie with playback history.
    pub(crate) fn load_movie_file_candidates(
        &self,
        conn: &Connection,
        movie_id: u64,
    ) -> Result<Vec<FileCandidate>, StorageError> {
        let _ = self;
        load_file_candidates(conn, "movie_files", "movie_id", movie_id)
    }
}
