mod crud;
mod moves;
mod scan;
mod snapshot;

pub use snapshot::{ScanSnapshot, SnapshotMatch};

use crate::folders::{effective_rule_for_path, load_source_rules};
use crate::tracks::{canonical_tracks, load_tracks, replace_tracks_on, validate_tracks};
use crate::util::{
    bump_revision, file_match_state_from_str, folder_of_locator, hdr_from_str, hdr_str,
    invalid_column, normalize_folder_path, now_epoch_sec, path_within_folder, scan_status_from_str,
    source_kind_from_str, source_kind_str, validate_relative_path,
};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use std::collections::HashSet;
use velox_model::library::{
    ConfirmedMove, FileMetadata, FileProbe, LibraryFile, MoveCandidate, RemovedSource,
    ScanBatchResult, ScanFinish, ScanSession, ScanStatus, ScannedFile, Source, SourceInput,
    SourceKind,
};

/// Smallest file size eligible for rename/move recognition (1 MiB).
pub const MIN_MOVED_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum allowed modification time difference for rename/move recognition.
pub const MOVE_TIME_TOLERANCE_SECS: i64 = 2;

/// Options for finishing a scan.
#[derive(Debug, Clone, Default)]
pub struct FinishScanOptions {
    /// Allow an empty scan to mark previously known files missing.
    pub allow_empty: bool,
    /// Folders that could not be listed completely; files below them are kept.
    pub unreadable_folders: Vec<String>,
    /// Move pairs confirmed by the scanner.
    pub moves: Vec<ConfirmedMove>,
    /// When present, attachments of folders not listed in this scan are removed.
    pub scanned_folders: Option<Vec<String>>,
}

/// Read-only facts used to skip an unchanged attachment-only scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanGuardInfo {
    pub source_ready: bool,
    pub has_files_in_scope: bool,
    pub attachment_folders: u64,
    pub has_in_progress_scan: bool,
}

/// Fast non-cryptographic hasher (FxHash) for internal scan-only hash maps and sets.
#[derive(Default)]
pub struct FastHasher(u64);

impl std::hash::Hasher for FastHasher {
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        const K: u64 = 0x517cc1b727220a95;
        let mut hash = self.0;
        while bytes.len() >= 8 {
            let word = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
            hash = (hash.rotate_left(5) ^ word).wrapping_mul(K);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let word = u32::from_ne_bytes(bytes[..4].try_into().unwrap()) as u64;
            hash = (hash.rotate_left(5) ^ word).wrapping_mul(K);
            bytes = &bytes[4..];
        }
        for &byte in bytes {
            hash = (hash.rotate_left(5) ^ (byte as u64)).wrapping_mul(K);
        }
        self.0 = hash;
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

pub type FastBuildHasher = std::hash::BuildHasherDefault<FastHasher>;
pub type FastHashMap<K, V> = std::collections::HashMap<K, V, FastBuildHasher>;
pub type FastHashSet<K> = std::collections::HashSet<K, FastBuildHasher>;

/// Outcome of removing a file that should not have been written in a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardResult {
    /// A file row created during this scan was deleted.
    RemovedNew,
    /// A previously known file was removed from this scan's seen set.
    MarkedUnseen,
    /// The locator was not part of this scan.
    NotScanned,
}

pub(super) type ExistingFileScanRow =
    (i64, i64, Option<i64>, Option<String>, Option<i64>, i64, i64);

pub(super) type ExistingProbeRow = (
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    i64,
    i64,
);

pub(crate) const FILE_COLUMNS: &str = "id, source_id, locator, folder, size_bytes, \
    modified_at_epoch_sec, etag, duration_ms, width, height, video_codec, hdr_format, \
    audio_codec, audio_channels, bit_rate_bps, has_atmos, first_seen_at_epoch_sec, \
    missing_since_epoch_sec, match_state, in_library, display_name";
pub(crate) const FILE_COLUMN_COUNT: usize = 21;

pub(crate) fn file_from_row(row: &Row<'_>, offset: usize) -> rusqlite::Result<LibraryFile> {
    let id: i64 = row.get(offset)?;
    let source_id: i64 = row.get(offset + 1)?;
    let locator: String = row.get(offset + 2)?;
    let folder: String = row.get(offset + 3)?;
    let size_bytes: i64 = row.get(offset + 4)?;
    let modified_at_epoch_sec: Option<i64> = row.get(offset + 5)?;
    let etag: Option<String> = row.get(offset + 6)?;
    let duration_ms: Option<i64> = row.get(offset + 7)?;
    let width: Option<i64> = row.get(offset + 8)?;
    let height: Option<i64> = row.get(offset + 9)?;
    let video_codec: Option<String> = row.get(offset + 10)?;
    let hdr_raw: Option<String> = row.get(offset + 11)?;
    let audio_codec: Option<String> = row.get(offset + 12)?;
    let audio_channels: Option<i64> = row.get(offset + 13)?;
    let first_seen_at_epoch_sec: i64 = row.get(offset + 16)?;
    let missing_since_epoch_sec: Option<i64> = row.get(offset + 17)?;
    let match_state_raw: String = row.get(offset + 18)?;
    let match_state = file_match_state_from_str(&match_state_raw).ok_or_else(|| {
        invalid_column(
            offset + 18,
            format!("unknown file match state {match_state_raw}"),
        )
    })?;
    let in_library = row.get::<_, i64>(offset + 19)? != 0;
    let display_name: String = row.get(offset + 20)?;
    let hdr_format = match hdr_raw {
        Some(raw) => Some(
            hdr_from_str(&raw)
                .ok_or_else(|| invalid_column(offset + 11, format!("unknown hdr format {raw}")))?,
        ),
        None => None,
    };
    Ok(LibraryFile {
        id: id as u64,
        source_id: source_id as u64,
        locator,
        display_name: Some(display_name).filter(|name| !name.is_empty()),
        folder,
        metadata: FileMetadata {
            size_bytes: size_bytes.max(0) as u64,
            modified_at_epoch_sec,
            etag,
            duration_ms: duration_ms.map(|v| v.max(0) as u64),
            width: width.map(|v| v.max(0) as u32),
            height: height.map(|v| v.max(0) as u32),
            video_codec,
            hdr_format,
            audio_codec,
            audio_channels: audio_channels.map(|v| v.max(0) as u32),
        },
        first_seen_at_epoch_sec,
        missing_since_epoch_sec,
        match_state,
        in_library,
    })
}

pub(crate) fn load_file(
    conn: &Connection,
    file_id: u64,
) -> Result<Option<LibraryFile>, StorageError> {
    let sql = format!("SELECT {FILE_COLUMNS} FROM files WHERE id = ?1");
    conn.query_row(&sql, params![file_id as i64], |row| file_from_row(row, 0))
        .optional()
        .map_err(StorageError::from)
}

pub fn is_sensitive_option_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if [
        "password",
        "passwd",
        "pwd",
        "secret",
        "token",
        "credential",
        "authorization",
        "auth",
        "apikey",
        "api_key",
        "api-key",
        "privatekey",
        "private_key",
        "private-key",
        "accesskey",
        "access_key",
        "access-key",
        "密码",
        "令牌",
        "密钥",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return true;
    }
    lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|part| part == "key" || part == "pass" || part == "pw")
}

pub(super) fn validate_options(options: &str) -> Result<(), StorageError> {
    let trimmed = options.trim();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return Ok(());
    }
    let value: serde_json::Value = serde_json::from_str(trimmed).map_err(|error| {
        StorageError::InvalidData(format!("source options JSON is invalid: {error}"))
    })?;
    fn inspect(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(map) => map
                .iter()
                .any(|(key, value)| is_sensitive_option_key(key) || inspect(value)),
            serde_json::Value::Array(list) => list.iter().any(inspect),
            _ => false,
        }
    }
    if inspect(&value) {
        return Err(StorageError::InvalidData(
            "source options must not contain secret fields".to_string(),
        ));
    }
    Ok(())
}

pub(super) fn validate_source_address(kind: SourceKind, address: &str) -> Result<(), StorageError> {
    if address.trim().is_empty() {
        return Err(StorageError::InvalidData(
            "source address must not be empty".to_string(),
        ));
    }
    if kind == SourceKind::Local {
        return Ok(());
    }
    let parsed = url::Url::parse(address).map_err(|error| {
        StorageError::InvalidData(format!("source address is not a valid URL: {error}"))
    })?;
    if parsed.host_str().is_none() {
        return Err(StorageError::InvalidData(
            "source URL must include a host".to_string(),
        ));
    }
    if parsed.password().is_some() {
        return Err(StorageError::InvalidData(
            "source address must not contain a password; store a credential reference instead"
                .to_string(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(StorageError::InvalidData(
            "source address must not contain query parameters or fragments".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_source_parts(
    kind: SourceKind,
    address: &str,
    options: &str,
) -> Result<(), StorageError> {
    validate_source_address(kind, address)?;
    validate_options(options)
}

pub(super) fn validate_source_input(input: &SourceInput) -> Result<(), StorageError> {
    validate_source_parts(input.kind, &input.address, &input.options)
}

pub(crate) fn trim_scans(conn: &Connection, source_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM scans
         WHERE source_id = ?1 AND id NOT IN (
             SELECT id FROM scans WHERE source_id = ?1 ORDER BY id DESC LIMIT 20
         )",
        params![source_id],
    )?;
    Ok(())
}

pub(super) fn source_from_row(row: &Row<'_>) -> rusqlite::Result<Source> {
    let id: i64 = row.get(0)?;
    let kind_raw: String = row.get(1)?;
    let kind = source_kind_from_str(&kind_raw)
        .ok_or_else(|| invalid_column(1, format!("unknown source kind {kind_raw}")))?;
    let last_status_raw: Option<String> = row.get(8)?;
    let last_scan_status = match last_status_raw {
        Some(raw) => Some(
            scan_status_from_str(&raw)
                .ok_or_else(|| invalid_column(8, format!("unknown scan status {raw}")))?,
        ),
        None => None,
    };
    Ok(Source {
        id: id as u64,
        kind,
        name: row.get(2)?,
        address: row.get(3)?,
        options: row.get(4)?,
        credential_ref: row.get(5)?,
        sort_order: row.get(6)?,
        available: row.get::<_, i64>(7)? != 0,
        last_scan_status,
        last_scan_at_epoch_sec: row.get(9)?,
        last_scan_message: row.get(10)?,
        created_at_epoch_sec: row.get(11)?,
        last_connected_at_epoch_sec: row.get(12)?,
        first_full_scan_at_epoch_sec: row.get(13)?,
    })
}

const SOURCE_COLUMNS: &str = "id, kind, name, address, options, credential_ref, \
    sort_order, available, last_scan_status, last_scan_at_epoch_sec, last_scan_message, \
    created_at_epoch_sec, last_connected_at_epoch_sec, first_full_scan_at_epoch_sec";

pub(super) fn load_source(conn: &Connection, id: u64) -> Result<Option<Source>, StorageError> {
    let sql = format!(
        "SELECT {SOURCE_COLUMNS} FROM sources
         WHERE id = ?1 AND removed_at_epoch_sec IS NULL"
    );
    conn.query_row(&sql, params![id as i64], source_from_row)
        .optional()
        .map_err(StorageError::from)
}

pub(super) fn insert_source_tx(
    tx: &Connection,
    input: &SourceInput,
    rules: Option<&[velox_model::library::LibraryFolderRule]>,
) -> Result<Source, StorageError> {
    validate_source_input(input)?;
    let normalized_rules = match rules {
        Some(rules) => {
            let mut normalized = Vec::new();
            for rule in rules {
                let path = normalize_folder_path(&rule.path)?;
                let item = velox_model::library::LibraryFolderRule {
                    path,
                    included: rule.included,
                    kind: rule.kind,
                };
                if let Some(existing) = normalized
                    .iter_mut()
                    .find(|r: &&mut velox_model::library::LibraryFolderRule| r.path == item.path)
                {
                    *existing = item;
                } else {
                    normalized.push(item);
                }
            }
            normalized.sort_by(
                |a: &velox_model::library::LibraryFolderRule,
                 b: &velox_model::library::LibraryFolderRule| a.path.cmp(&b.path),
            );
            Some(normalized)
        }
        None => None,
    };
    let active_duplicate: Option<i64> = tx
        .query_row(
            "SELECT id FROM sources
             WHERE kind = ?1 AND address = ?2 AND removed_at_epoch_sec IS NULL
             ORDER BY id ASC LIMIT 1",
            params![source_kind_str(input.kind), input.address],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = active_duplicate {
        return Err(StorageError::DuplicateSource { id: id as u64 });
    }
    let now = now_epoch_sec();
    let max_order: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) FROM sources
         WHERE removed_at_epoch_sec IS NULL",
        [],
        |row| row.get(0),
    )?;
    let removed: Option<i64> = tx
        .query_row(
            "SELECT id FROM sources
             WHERE kind = ?1 AND address = ?2 AND removed_at_epoch_sec IS NOT NULL
             ORDER BY id DESC LIMIT 1",
            params![source_kind_str(input.kind), input.address],
            |row| row.get(0),
        )
        .optional()?;
    let id = if let Some(id) = removed {
        tx.execute(
            "UPDATE sources SET
                name = ?1, options = ?2, credential_ref = ?3,
                removed_at_epoch_sec = NULL, available = 1, sort_order = ?4,
                last_connected_at_epoch_sec = NULL
             WHERE id = ?5",
            params![
                input.name,
                input.options,
                input.credential_ref,
                max_order + 1,
                id
            ],
        )?;
        id as u64
    } else {
        tx.execute(
            "INSERT INTO sources (
                kind, name, address, options, credential_ref, sort_order,
                available, created_at_epoch_sec
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
            params![
                source_kind_str(input.kind),
                input.name,
                input.address,
                input.options,
                input.credential_ref,
                max_order + 1,
                now,
            ],
        )?;
        tx.last_insert_rowid() as u64
    };
    if let Some(rules) = normalized_rules {
        tx.execute(
            "DELETE FROM library_folders WHERE source_id = ?1",
            params![id as i64],
        )?;
        let mut stmt = tx.prepare(
            "INSERT INTO library_folders (source_id, path, included, kind)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for rule in &rules {
            stmt.execute(params![
                id as i64,
                rule.path,
                rule.included as i64,
                rule.kind.as_str(),
            ])?;
        }
    }
    let source = load_source(tx, id)?
        .ok_or_else(|| StorageError::InvalidState("created source disappeared".into()))?;
    bump_revision(tx)?;
    Ok(source)
}

/// Stores one probe; true when anything about the file changed. The caller
/// validates the tracks and moves the revision.
pub(crate) fn apply_probe_on(
    tx: &rusqlite::Transaction<'_>,
    file_id: u64,
    probe: &FileProbe,
) -> Result<bool, StorageError> {
    let old: Option<ExistingProbeRow> = tx
        .query_row(
            "SELECT duration_ms, width, height, video_codec, hdr_format,
                    audio_codec, audio_channels, bit_rate_bps, has_atmos, probed
             FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                ))
            },
        )
        .optional()?;
    let Some(old) = old else {
        return Err(StorageError::NotFound {
            entity: "file",
            id: file_id,
        });
    };
    let new_tracks = canonical_tracks(&probe.tracks);
    let old_tracks = load_tracks(tx, file_id)?;
    let new_values = (
        probe.duration_ms.map(|v| v as i64),
        probe.width.map(|v| v as i64),
        probe.height.map(|v| v as i64),
        probe.video_codec.clone(),
        probe.hdr_format.map(hdr_str).map(str::to_string),
        probe.audio_codec.clone(),
        probe.audio_channels.map(|v| v as i64),
        probe.bit_rate_bps.map(|v| v as i64),
        probe.has_atmos as i64,
    );
    let new_quality = (
        probe.frame_rate_milli.map(i64::from),
        i64::from(probe.has_hdr10_plus),
        probe.best_audio.map(|kind| kind.as_str().to_string()),
        probe.best_audio_channels.map(i64::from),
    );
    let old_quality: (Option<i64>, i64, Option<String>, Option<i64>) = tx.query_row(
        "SELECT frame_rate_milli, has_hdr10_plus, best_audio, best_audio_channels
         FROM files WHERE id = ?1",
        params![file_id as i64],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let old_values = (
        old.0,
        old.1,
        old.2,
        old.3.clone(),
        old.4.clone(),
        old.5.clone(),
        old.6,
        old.7,
        old.8,
    );
    let changed = old.9 != 1
        || new_values != old_values
        || new_quality != old_quality
        || new_tracks != old_tracks;
    if changed {
        tx.execute(
            "UPDATE files SET
                duration_ms = ?1, width = ?2, height = ?3, video_codec = ?4,
                hdr_format = ?5, audio_codec = ?6, audio_channels = ?7,
                bit_rate_bps = ?8, has_atmos = ?9, probed = 1,
                frame_rate_milli = ?11, has_hdr10_plus = ?12, best_audio = ?13,
                best_audio_channels = ?14
             WHERE id = ?10",
            params![
                new_values.0,
                new_values.1,
                new_values.2,
                new_values.3,
                new_values.4,
                new_values.5,
                new_values.6,
                new_values.7,
                new_values.8,
                file_id as i64,
                new_quality.0,
                new_quality.1,
                new_quality.2,
                new_quality.3,
            ],
        )?;
        replace_tracks_on(tx, file_id, &new_tracks)?;
    }
    Ok(changed)
}

/// Fails unless the source exists and has not been removed.
pub(crate) fn require_source(tx: &Transaction<'_>, source_id: u64) -> Result<(), StorageError> {
    let source_exists: Option<i64> = tx
        .query_row(
            "SELECT id FROM sources
             WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
            params![source_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    match source_exists {
        Some(_) => Ok(()),
        None => Err(StorageError::NotFound {
            entity: "source",
            id: source_id,
        }),
    }
}

/// The id of a file of an existing source, adding a placeholder outside the
/// library when the file is new. The path must already be validated.
pub(crate) fn register_file_on(
    tx: &Transaction<'_>,
    source_id: u64,
    locator: &str,
    size_bytes: u64,
    modified_at_epoch_sec: Option<i64>,
) -> Result<u64, StorageError> {
    let existing: Option<i64> = tx
        .query_row(
            "SELECT id FROM files WHERE source_id = ?1 AND locator = ?2",
            params![source_id as i64, locator],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        return Ok(id as u64);
    }
    tx.execute(
        "INSERT INTO files (
            source_id, locator, folder, size_bytes, modified_at_epoch_sec,
            first_seen_at_epoch_sec, seen_in_scan, probed, in_library
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, 0)",
        params![
            source_id as i64,
            locator,
            folder_of_locator(locator),
            size_bytes as i64,
            modified_at_epoch_sec,
            now_epoch_sec()
        ],
    )?;
    let id = tx.last_insert_rowid() as u64;
    bump_revision(tx)?;
    Ok(id)
}
