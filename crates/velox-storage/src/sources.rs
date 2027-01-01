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

type ExistingFileScanRow = (i64, i64, Option<i64>, Option<String>, Option<i64>, i64, i64);

type ExistingProbeRow = (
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
    missing_since_epoch_sec, match_state, in_library";
pub(crate) const FILE_COLUMN_COUNT: usize = 20;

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

fn validate_options(options: &str) -> Result<(), StorageError> {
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

fn validate_source_address(kind: SourceKind, address: &str) -> Result<(), StorageError> {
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

fn validate_source_input(input: &SourceInput) -> Result<(), StorageError> {
    validate_source_parts(input.kind, &input.address, &input.options)
}

fn trim_scans(conn: &Connection, source_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM scans
         WHERE source_id = ?1 AND id NOT IN (
             SELECT id FROM scans WHERE source_id = ?1 ORDER BY id DESC LIMIT 20
         )",
        params![source_id],
    )?;
    Ok(())
}

fn source_from_row(row: &Row<'_>) -> rusqlite::Result<Source> {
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

fn load_source(conn: &Connection, id: u64) -> Result<Option<Source>, StorageError> {
    let sql = format!(
        "SELECT {SOURCE_COLUMNS} FROM sources
         WHERE id = ?1 AND removed_at_epoch_sec IS NULL"
    );
    conn.query_row(&sql, params![id as i64], source_from_row)
        .optional()
        .map_err(StorageError::from)
}

fn insert_source_tx(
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

impl VeloxDatabase {
    /// Creates a media source and its folder rules in one transaction.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn create_source_with_library_folders(
        &self,
        input: &SourceInput,
        rules: &[velox_model::library::LibraryFolderRule],
    ) -> Result<Source, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let source = insert_source_tx(&tx, input, Some(rules))?;
        tx.commit()?;
        Ok(source)
    }

    /// Creates a media source and returns it.
    ///
    /// A previously removed source with the same kind and address is restored
    /// in place, keeping its id while taking the new name, options and
    /// credential reference.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn create_source(&self, input: &SourceInput) -> Result<Source, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let source = insert_source_tx(&tx, input, None)?;
        tx.commit()?;
        Ok(source)
    }

    /// Reads one active source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_source(&self, source_id: u64) -> Result<Option<Source>, StorageError> {
        let conn = self.read_conn()?;
        load_source(&conn, source_id)
    }

    /// Updates a source's user-editable fields and returns the stored source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn update_source(
        &self,
        source_id: u64,
        input: &SourceInput,
    ) -> Result<Source, StorageError> {
        validate_source_input(input)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let duplicate: Option<i64> = tx
            .query_row(
                "SELECT id FROM sources
                 WHERE kind = ?1 AND address = ?2 AND removed_at_epoch_sec IS NULL
                   AND id != ?3
                 ORDER BY id ASC LIMIT 1",
                params![source_kind_str(input.kind), input.address, source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = duplicate {
            return Err(StorageError::DuplicateSource { id: id as u64 });
        }
        let old: Option<(String, String, String, String, Option<String>)> = tx
            .query_row(
                "SELECT kind, name, address, options, credential_ref FROM sources
                 WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                params![source_id as i64],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some(old) = old else {
            return Err(StorageError::NotFound {
                entity: "source",
                id: source_id,
            });
        };
        let kind_value = source_kind_str(input.kind);
        let unchanged = old.0 == kind_value
            && old.1 == input.name
            && old.2 == input.address
            && old.3 == input.options
            && old.4 == input.credential_ref;
        if !unchanged {
            tx.execute(
                "UPDATE sources SET
                    kind = ?1, name = ?2, address = ?3, options = ?4,
                    credential_ref = ?5
                 WHERE id = ?6",
                params![
                    kind_value,
                    input.name,
                    input.address,
                    input.options,
                    input.credential_ref,
                    source_id as i64,
                ],
            )?;
            bump_revision(&tx)?;
        }
        let source = load_source(&tx, source_id)?.ok_or(StorageError::NotFound {
            entity: "source",
            id: source_id,
        })?;
        tx.commit()?;
        Ok(source)
    }

    /// Removes a source without touching files, links or playback progress.
    ///
    /// Clears the stored credential reference, cancels running scans and
    /// returns the removed source information, including the previous
    /// credential reference when one existed.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn remove_source(&self, source_id: u64) -> Result<Option<RemovedSource>, StorageError> {
        self.remove_source_as(source_id, false)
    }

    /// Removes a source another device removed, without recording a change.
    pub fn remove_synced_source(
        &self,
        source_id: u64,
    ) -> Result<Option<RemovedSource>, StorageError> {
        self.remove_source_as(source_id, true)
    }

    fn remove_source_as(
        &self,
        source_id: u64,
        synced: bool,
    ) -> Result<Option<RemovedSource>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let old_credential: Option<Option<String>> = tx
            .query_row(
                "SELECT credential_ref FROM sources
                 WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                params![source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        let Some(old_credential) = old_credential else {
            return Ok(None);
        };
        let now = now_epoch_sec();
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id IN (
                SELECT id FROM scans
                WHERE source_id = ?1 AND status = 'in_progress'
            )",
            params![source_id as i64],
        )?;
        tx.execute(
            "UPDATE scans
             SET status = 'interrupted', finished_at_epoch_sec = ?1
             WHERE source_id = ?2 AND status = 'in_progress'",
            params![now, source_id as i64],
        )?;
        tx.execute(
            "DELETE FROM folder_attachments WHERE source_id = ?1",
            params![source_id as i64],
        )?;
        tx.execute(
            "DELETE FROM images WHERE source_id = ?1",
            params![source_id as i64],
        )?;
        let mark = || -> Result<(), StorageError> {
            tx.execute(
                "UPDATE sources
                 SET removed_at_epoch_sec = ?1, credential_ref = NULL
                 WHERE id = ?2 AND removed_at_epoch_sec IS NULL",
                params![now, source_id as i64],
            )?;
            Ok(())
        };
        if synced {
            crate::sync::muted(&tx, mark)?;
        } else {
            mark()?;
        }
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(Some(RemovedSource {
            credential_ref: old_credential,
        }))
    }

    /// Permanently deletes a removed source, its files, links, progress and
    /// any media entries left without files. Returns false when the source no
    /// longer exists.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn purge_source(&self, source_id: u64) -> Result<bool, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let removed: Option<Option<i64>> = tx
            .query_row(
                "SELECT removed_at_epoch_sec FROM sources WHERE id = ?1",
                params![source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        let Some(removed_at) = removed else {
            return Ok(false);
        };
        if removed_at.is_none() {
            return Err(StorageError::InvalidState(format!(
                "source {source_id} must be removed before purging"
            )));
        }
        tx.execute(
            "DELETE FROM sources WHERE id = ?1",
            params![source_id as i64],
        )?;
        let orphan_movies: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM movies m
                 WHERE NOT EXISTS (SELECT 1 FROM movie_files mf WHERE mf.movie_id = m.id)",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            ids
        };
        let orphan_shows: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM shows s
                 WHERE NOT EXISTS (
                     SELECT 1 FROM episodes e
                     JOIN episode_files ef ON ef.episode_id = e.id
                     WHERE e.show_id = s.id
                 )",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            ids
        };
        // The titles may still be on other devices, so this is not recorded.
        crate::sync::muted(&tx, || {
            for movie_id in &orphan_movies {
                tx.execute(
                    "DELETE FROM track_choices WHERE scope_id = ?1",
                    params![format!("movie:{movie_id}")],
                )?;
            }
            for show_id in &orphan_shows {
                tx.execute(
                    "DELETE FROM track_choices WHERE scope_id = ?1",
                    params![format!("show:{show_id}")],
                )?;
            }
            Ok(())
        })?;
        tx.execute(
            "DELETE FROM movies WHERE id IN (
                SELECT m.id FROM movies m
                WHERE NOT EXISTS (SELECT 1 FROM movie_files mf WHERE mf.movie_id = m.id)
            )",
            [],
        )?;
        tx.execute(
            "DELETE FROM episodes WHERE id IN (
                SELECT e.id FROM episodes e
                WHERE NOT EXISTS (SELECT 1 FROM episode_files ef WHERE ef.episode_id = e.id)
            )",
            [],
        )?;
        tx.execute(
            "DELETE FROM shows WHERE id IN (
                SELECT s.id FROM shows s
                WHERE NOT EXISTS (SELECT 1 FROM episodes e WHERE e.show_id = s.id)
            )",
            [],
        )?;
        tx.execute(
            "DELETE FROM seasons WHERE NOT EXISTS (
                SELECT 1 FROM episodes e WHERE e.season_id = seasons.id
            )",
            [],
        )?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(true)
    }

    /// Records that a scan of the whole source has finished, listing and
    /// recognizing both. Only the first time is kept. The mark lives as long
    /// as the source's titles: removing keeps it, purging deletes it.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn record_first_full_scan(&self, source_id: u64) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "UPDATE sources SET first_full_scan_at_epoch_sec = ?1
             WHERE id = ?2 AND removed_at_epoch_sec IS NULL
               AND first_full_scan_at_epoch_sec IS NULL",
            params![now_epoch_sec(), source_id as i64],
        )?;
        Ok(())
    }

    /// Updates the persisted last-connected timestamp for an active source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_source_last_connected_at(
        &self,
        source_id: u64,
        epoch_sec: i64,
    ) -> Result<(), StorageError> {
        let conn = self.write_conn()?;
        conn.execute(
            "UPDATE sources SET last_connected_at_epoch_sec = ?1
             WHERE id = ?2 AND removed_at_epoch_sec IS NULL",
            params![epoch_sec, source_id as i64],
        )?;
        Ok(())
    }

    /// Lists credential references still referenced by active sources.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_active_credential_refs(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT credential_ref FROM sources
             WHERE removed_at_epoch_sec IS NULL AND credential_ref IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut refs = Vec::new();
        for row in rows {
            refs.push(row?);
        }
        Ok(refs)
    }

    /// Finds an active source by kind and canonical address.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn find_active_source_by_address(
        &self,
        kind: SourceKind,
        address: &str,
    ) -> Result<Option<Source>, StorageError> {
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {SOURCE_COLUMNS} FROM sources
             WHERE kind = ?1 AND address = ?2 AND removed_at_epoch_sec IS NULL
             ORDER BY id ASC LIMIT 1"
        );
        conn.query_row(
            &sql,
            params![source_kind_str(kind), address],
            source_from_row,
        )
        .optional()
        .map_err(StorageError::from)
    }

    /// Lists active sources ordered by explicit sort order, then id.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_sources(&self) -> Result<Vec<Source>, StorageError> {
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {SOURCE_COLUMNS} FROM sources
             WHERE removed_at_epoch_sec IS NULL
             ORDER BY sort_order ASC, id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], source_from_row)?;
        let mut sources = Vec::new();
        for row in rows {
            sources.push(row?);
        }
        Ok(sources)
    }

    /// Puts the listed active source ids first in the given order and keeps
    /// remaining active sources after them in their previous order.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn reorder_sources(&self, ordered_ids: &[u64]) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let existing: Vec<u64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM sources
                 WHERE removed_at_epoch_sec IS NULL
                 ORDER BY sort_order ASC, id ASC",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row? as u64);
            }
            ids
        };
        let existing_set: HashSet<u64> = existing.iter().copied().collect();
        let mut seen = HashSet::new();
        let mut final_order = Vec::with_capacity(existing.len());
        for id in ordered_ids {
            if existing_set.contains(id) && seen.insert(*id) {
                final_order.push(*id);
            }
        }
        for id in &existing {
            if seen.insert(*id) {
                final_order.push(*id);
            }
        }
        if final_order != existing {
            let mut stmt = tx.prepare(
                "UPDATE sources SET sort_order = ?1
                 WHERE id = ?2 AND removed_at_epoch_sec IS NULL",
            )?;
            for (index, id) in final_order.iter().enumerate() {
                stmt.execute(params![index as i64, *id as i64])?;
            }
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Marks an active source available or unavailable without running a scan.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_source_available(
        &self,
        source_id: u64,
        available: bool,
    ) -> Result<bool, StorageError> {
        let conn = self.write_conn()?;
        let changed = conn.execute(
            "UPDATE sources SET available = ?1
             WHERE id = ?2 AND removed_at_epoch_sec IS NULL AND available != ?1",
            params![available as i64, source_id as i64],
        )?;
        if changed > 0 {
            bump_revision(&conn)?;
        }
        Ok(changed > 0)
    }

    /// Registers a file by source and locator without scanning it.
    ///
    /// Registered files are outside the media library until a scan adds them.
    /// They are not marked missing by scans until a scan has actually seen
    /// them. Returns the file id, creating a placeholder if needed.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn register_file(&self, source_id: u64, locator: &str) -> Result<u64, StorageError> {
        self.register_file_with_facts(source_id, locator, 0, None)
    }

    /// The id of a known file, whether or not a scan has added it.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn find_file(&self, source_id: u64, locator: &str) -> Result<Option<u64>, StorageError> {
        let id: Option<i64> = self
            .read_conn()?
            .query_row(
                "SELECT id FROM files WHERE source_id = ?1 AND locator = ?2",
                params![source_id as i64, locator],
                |row| row.get(0),
            )
            .optional()?;
        Ok(id.map(|id| id as u64))
    }

    /// Like [`VeloxDatabase::register_file`], recording the size and
    /// modification time of a new placeholder. A known file is left as it is.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn register_file_with_facts(
        &self,
        source_id: u64,
        locator: &str,
        size_bytes: u64,
        modified_at_epoch_sec: Option<i64>,
    ) -> Result<u64, StorageError> {
        validate_relative_path(locator, false)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        require_source(&tx, source_id)?;
        let file_id = register_file_on(&tx, source_id, locator, size_bytes, modified_at_epoch_sec)?;
        tx.commit()?;
        Ok(file_id)
    }

    /// Reads guard facts for an unchanged attachment-only scan.
    ///
    /// Returns `None` when the source no longer exists. Performs read-only
    /// SQLite access.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn scan_guard_info(
        &self,
        source_id: u64,
        scope: &str,
    ) -> Result<Option<ScanGuardInfo>, StorageError> {
        let scope = normalize_folder_path(scope)?;
        let conn = self.read_conn()?;
        let ready: Option<i64> = conn
            .query_row(
                "SELECT CASE WHEN available = 1 AND last_scan_status = 'completed'
                              THEN 1 ELSE 0 END
                 FROM sources
                 WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                params![source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        let Some(ready) = ready else {
            return Ok(None);
        };
        let has_files_in_scope = if scope.is_empty() {
            conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM files WHERE source_id = ?1)",
                params![source_id as i64],
                |row| row.get::<_, i64>(0),
            )? != 0
        } else {
            conn.query_row(
                "SELECT EXISTS (
                    SELECT 1 FROM files
                    WHERE source_id = ?1
                      AND (locator = ?2
                           OR substr(locator, 1, length(?2) + 1) = ?2 || '/')
                )",
                params![source_id as i64, scope],
                |row| row.get::<_, i64>(0),
            )? != 0
        };
        let attachment_folders: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT folder) FROM folder_attachments WHERE source_id = ?1",
            params![source_id as i64],
            |row| row.get(0),
        )?;
        let has_in_progress_scan = conn.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM scans WHERE source_id = ?1 AND status = 'in_progress'
            )",
            params![source_id as i64],
            |row| row.get::<_, i64>(0),
        )? != 0;
        Ok(Some(ScanGuardInfo {
            source_ready: ready != 0,
            has_files_in_scope,
            attachment_folders: attachment_folders.max(0) as u64,
            has_in_progress_scan,
        }))
    }

    /// Starts a scan session for an active source covering the whole source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn begin_scan(&self, source_id: u64) -> Result<ScanSession, StorageError> {
        self.begin_scan_in_scope(source_id, "")
    }

    /// Starts a scan session for an active source limited to `scope`.
    ///
    /// `scope` is a folder path relative to the source; the empty string means
    /// the whole source. Any older unfinished scan of the same source is
    /// interrupted, regardless of scope.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn begin_scan_in_scope(
        &self,
        source_id: u64,
        scope: &str,
    ) -> Result<ScanSession, StorageError> {
        let scope = normalize_folder_path(scope)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT id FROM sources
                 WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                params![source_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::NotFound {
                entity: "source",
                id: source_id,
            });
        }
        let started_at = now_epoch_sec();
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id IN (
                SELECT id FROM scans WHERE source_id = ?1 AND status = 'in_progress'
            )",
            params![source_id as i64],
        )?;
        tx.execute(
            "UPDATE scans SET status = 'interrupted', finished_at_epoch_sec = ?1
             WHERE source_id = ?2 AND status = 'in_progress'",
            params![started_at, source_id as i64],
        )?;
        tx.execute(
            "INSERT INTO scans (source_id, scope, started_at_epoch_sec, status)
             VALUES (?1, ?2, ?3, 'in_progress')",
            params![source_id as i64, scope, started_at],
        )?;
        let id = tx.last_insert_rowid() as u64;
        trim_scans(&tx, source_id as i64)?;
        tx.commit()?;
        Ok(ScanSession {
            id,
            source_id,
            scope,
            started_at_epoch_sec: started_at,
        })
    }

    /// Writes one batch of discovered files for a running scan and reports
    /// which files are new, changed and unchanged.
    ///
    /// Invalid locators are skipped and returned in `skipped` without blocking
    /// the rest of the batch. New files enter the media library according to
    /// the source's folder rules with a pending match state. Only size,
    /// modified time and ETag are compared. Unchanged files keep their
    /// existing probe results; changed files have probe results and tracks
    /// cleared.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_scan_batch(
        &self,
        scan_id: u64,
        files: &[ScannedFile],
    ) -> Result<ScanBatchResult, StorageError> {
        let mut skipped = Vec::new();
        let mut valid = Vec::with_capacity(files.len());
        for item in files {
            match validate_relative_path(&item.locator, false) {
                Ok(()) => valid.push(item),
                Err(error) => skipped.push(velox_model::library::SkippedFile {
                    locator: item.locator.clone(),
                    reason: error.to_string(),
                }),
            }
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let rules = load_source_rules(&tx, source_id as u64)?;
        let now = now_epoch_sec();
        let mut result = ScanBatchResult {
            scan_id,
            new_file_ids: Vec::new(),
            changed_file_ids: Vec::new(),
            unchanged_file_ids: Vec::new(),
            skipped,
        };
        let mut changed_any = false;

        for item in valid {
            let mut inserted_new_row = false;
            let folder = folder_of_locator(&item.locator);
            let included = effective_rule_for_path(&rules, folder).included;
            let included_i64 = included as i64;
            let existing: Option<ExistingFileScanRow> = tx
                .query_row(
                    "SELECT id, size_bytes, modified_at_epoch_sec, etag, missing_since_epoch_sec,
                            seen_in_scan, in_library
                     FROM files WHERE source_id = ?1 AND locator = ?2",
                    params![source_id, item.locator],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                            row.get(6)?,
                        ))
                    },
                )
                .optional()?;

            let file_id = if let Some((
                id,
                old_size,
                old_modified,
                old_etag,
                missing_since,
                seen_in_scan,
                old_in_library,
            )) = existing
            {
                if seen_in_scan == 0 {
                    tx.execute(
                        "UPDATE files SET
                        folder = ?1,
                        size_bytes = ?2, modified_at_epoch_sec = ?3, etag = ?4,
                        duration_ms = NULL, width = NULL, height = NULL,
                        video_codec = NULL, hdr_format = NULL, audio_codec = NULL,
                        audio_channels = NULL, bit_rate_bps = NULL,
                        has_atmos = 0, probed = 0,
                        frame_rate_milli = NULL, has_hdr10_plus = 0,
                        best_audio = NULL, best_audio_channels = NULL,
                        first_seen_at_epoch_sec = ?5,
                        missing_since_epoch_sec = NULL, seen_in_scan = 1,
                        in_library = ?6
                     WHERE id = ?7",
                        params![
                            folder,
                            item.size_bytes as i64,
                            item.modified_at_epoch_sec,
                            item.etag,
                            now,
                            included_i64,
                            id,
                        ],
                    )?;
                    tx.execute("DELETE FROM file_tracks WHERE file_id = ?1", params![id])?;
                    tx.execute("DELETE FROM file_bars WHERE file_id = ?1", params![id])?;
                    crate::links::recompute_added_for_file(&tx, id as u64)?;
                    result.new_file_ids.push(id as u64);
                    changed_any = true;
                } else {
                    let etag_differs_without_modified = old_modified.is_none()
                        && item.modified_at_epoch_sec.is_none()
                        && old_etag.as_deref() != item.etag.as_deref();
                    let changed = old_size != item.size_bytes as i64
                        || old_modified != item.modified_at_epoch_sec
                        || etag_differs_without_modified;
                    if changed {
                        tx.execute(
                            "UPDATE files SET
                        folder = ?1,
                        size_bytes = ?2, modified_at_epoch_sec = ?3, etag = ?4,
                        duration_ms = NULL, width = NULL, height = NULL,
                        video_codec = NULL, hdr_format = NULL, audio_codec = NULL,
                        audio_channels = NULL, bit_rate_bps = NULL, has_atmos = 0,
                        probed = 0, frame_rate_milli = NULL, has_hdr10_plus = 0,
                        best_audio = NULL, best_audio_channels = NULL,
                        missing_since_epoch_sec = NULL, seen_in_scan = 1,
                        in_library = ?5
                     WHERE id = ?6",
                            params![
                                folder,
                                item.size_bytes as i64,
                                item.modified_at_epoch_sec,
                                item.etag,
                                included_i64,
                                id,
                            ],
                        )?;
                        tx.execute("DELETE FROM file_tracks WHERE file_id = ?1", params![id])?;
                        tx.execute("DELETE FROM file_bars WHERE file_id = ?1", params![id])?;
                        result.changed_file_ids.push(id as u64);
                        changed_any = true;
                    } else if missing_since.is_some() {
                        tx.execute(
                            "UPDATE files SET missing_since_epoch_sec = NULL,
                            seen_in_scan = 1, in_library = ?1, etag = ?2
                         WHERE id = ?3",
                            params![included_i64, item.etag, id],
                        )?;
                        result.unchanged_file_ids.push(id as u64);
                        changed_any = true;
                    } else {
                        let etag_changed = old_etag.as_deref() != item.etag.as_deref();
                        let membership_changed = old_in_library != included_i64;
                        if etag_changed || membership_changed {
                            tx.execute(
                                "UPDATE files SET seen_in_scan = 1, in_library = ?1, etag = ?2
                             WHERE id = ?3",
                                params![included_i64, item.etag, id],
                            )?;
                            changed_any = true;
                        }
                        result.unchanged_file_ids.push(id as u64);
                    }
                }
                id
            } else {
                tx.execute(
                    "INSERT INTO files (
                    source_id, locator, folder, size_bytes, modified_at_epoch_sec, etag,
                    first_seen_at_epoch_sec, seen_in_scan, probed, in_library
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 0, ?8)",
                    params![
                        source_id,
                        item.locator,
                        folder,
                        item.size_bytes as i64,
                        item.modified_at_epoch_sec,
                        item.etag,
                        now,
                        included_i64,
                    ],
                )?;
                let id = tx.last_insert_rowid();
                result.new_file_ids.push(id as u64);
                changed_any = true;
                inserted_new_row = true;
                id
            };
            tx.execute(
                "INSERT OR IGNORE INTO scan_seen_files (scan_id, file_id, is_new)
                 VALUES (?1, ?2, ?3)",
                params![scan_id as i64, file_id, inserted_new_row as i64],
            )?;
        }
        if changed_any {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(result)
    }

    /// Writes probe results and tracks for a known file in one transaction
    /// and marks it probed.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn write_file_probe(&self, file_id: u64, probe: &FileProbe) -> Result<(), StorageError> {
        validate_tracks(&probe.tracks)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        if apply_probe_on(&tx, file_id, probe)? {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Lists files that have not been probed yet, in batches.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_unprobed_files(&self, limit: usize) -> Result<Vec<LibraryFile>, StorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn()?;
        let sql = format!(
            "SELECT {FILE_COLUMNS} FROM present_files
             WHERE probed = 0
             ORDER BY id ASC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64], |row| file_from_row(row, 0))?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Finds possible rename/move pairs for a running scan.
    ///
    /// Old candidates are previously seen files of the source that were not
    /// seen in this scan and are not already missing. New candidates are files
    /// inserted during this scan. A pair requires equal size of at least
    /// [`MIN_MOVED_FILE_BYTES`], both modification times present and at most
    /// [`MOVE_TIME_TOLERANCE_SECS`] seconds apart. Ambiguous groups are
    /// resolved only by an identical file name that is unique on both sides.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn find_move_candidates(&self, scan_id: u64) -> Result<Vec<MoveCandidate>, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let old_rows = load_move_rows(
            &tx,
            "SELECT f.id, f.locator, f.size_bytes, f.modified_at_epoch_sec,
                    f.missing_since_epoch_sec IS NOT NULL
             FROM files f
             WHERE f.source_id = ?1
               AND f.seen_in_scan != 0
               AND NOT EXISTS (
                   SELECT 1 FROM scan_seen_files s
                   WHERE s.scan_id = ?2 AND s.file_id = f.id
               )
             ORDER BY f.id ASC",
            source_id,
            scan_id,
        )?;
        if old_rows.is_empty() {
            tx.commit()?;
            return Ok(Vec::new());
        }
        let new_rows = load_move_rows(
            &tx,
            "SELECT f.id, f.locator, f.size_bytes, f.modified_at_epoch_sec, 0
             FROM files f
             JOIN scan_seen_files s ON s.file_id = f.id AND s.scan_id = ?2
             WHERE f.source_id = ?1 AND s.is_new = 1
             ORDER BY f.id ASC",
            source_id,
            scan_id,
        )?;
        let candidates = pair_move_candidates(&old_rows, &new_rows);
        tx.commit()?;
        Ok(candidates)
    }

    /// Finishes a scan successfully with the original defaults.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn finish_scan(
        &self,
        scan_id: u64,
        allow_empty: bool,
        unreadable_folders: &[String],
    ) -> Result<ScanFinish, StorageError> {
        self.finish_scan_with_options(
            scan_id,
            &FinishScanOptions {
                allow_empty,
                unreadable_folders: unreadable_folders.to_vec(),
                moves: Vec::new(),
                scanned_folders: None,
            },
        )
    }

    /// Finishes a scan successfully, applying confirmed moves and optional
    /// attachment pruning in the same transaction.
    ///
    /// Unseen files are only marked missing inside the scan's scope, outside
    /// unreadable folders, and only when the scan was not rejected as an
    /// unexpected empty scan. Confirmed moves keep the old file id and all of
    /// its associations while updating its location, and remove the newly
    /// inserted duplicate row.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn finish_scan_with_options(
        &self,
        scan_id: u64,
        options: &FinishScanOptions,
    ) -> Result<ScanFinish, StorageError> {
        let mut normalized_unreadable = Vec::with_capacity(options.unreadable_folders.len());
        for folder in &options.unreadable_folders {
            normalized_unreadable.push(normalize_folder_path(folder)?);
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String, String)> = tx
            .query_row(
                "SELECT source_id, status, scope FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (source_id, status, scope) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let rules = load_source_rules(&tx, source_id as u64)?;
        let now = now_epoch_sec();
        let has_play_states: bool =
            tx.query_row("SELECT EXISTS (SELECT 1 FROM play_states)", [], |row| {
                row.get::<_, i64>(0)
            })? != 0;
        let has_links: bool = tx.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM movie_files
                UNION ALL SELECT 1 FROM episode_files
                LIMIT 1
            )",
            [],
            |row| row.get::<_, i64>(0),
        )? != 0;
        let mut moved = 0_u64;
        for mv in &options.moves {
            if apply_confirmed_move(
                &tx,
                scan_id,
                source_id,
                &rules,
                mv,
                has_play_states,
                has_links,
            )? {
                moved += 1;
            }
        }
        let files_seen: i64 = tx.query_row(
            "SELECT COUNT(*) FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
            |row| row.get(0),
        )?;
        let has_any_files: bool = if scope.is_empty() {
            tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM files WHERE source_id = ?1)",
                params![source_id],
                |row| row.get::<_, i64>(0),
            )? != 0
        } else {
            tx.query_row(
                "SELECT EXISTS (
                    SELECT 1 FROM files
                    WHERE source_id = ?1
                      AND (locator = ?2
                           OR substr(locator, 1, length(?2) + 1) = ?2 || '/')
                )",
                params![source_id, scope],
                |row| row.get::<_, i64>(0),
            )? != 0
        };
        let empty_scan_skipped =
            scope.is_empty() && files_seen == 0 && has_any_files && !options.allow_empty;
        let marked = if empty_scan_skipped {
            0
        } else {
            let candidates: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, locator FROM files
                     WHERE source_id = ?1
                       AND in_library = 1
                       AND seen_in_scan != 0
                       AND missing_since_epoch_sec IS NULL
                       AND id NOT IN (
                           SELECT file_id FROM scan_seen_files WHERE scan_id = ?2
                       )",
                )?;
                let rows = stmt.query_map(params![source_id, scan_id as i64], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut list = Vec::new();
                for row in rows {
                    list.push(row?);
                }
                list
            };
            let mut marked = 0_u64;
            let mut update = tx.prepare(
                "UPDATE files SET missing_since_epoch_sec = ?1
                 WHERE id = ?2 AND missing_since_epoch_sec IS NULL",
            )?;
            for (id, locator) in candidates {
                if !scope.is_empty() && !path_within_folder(&locator, &scope) {
                    continue;
                }
                if normalized_unreadable
                    .iter()
                    .any(|folder| path_within_folder(&locator, folder))
                {
                    continue;
                }
                marked += update.execute(params![now, id])? as u64;
            }
            marked
        };
        let mut attachments_deleted = 0_u64;
        if !empty_scan_skipped {
            if let Some(scanned_folders) = &options.scanned_folders {
                let scanned: HashSet<&str> = scanned_folders.iter().map(String::as_str).collect();
                let attachment_rows: Vec<(String, String, String)> = {
                    let mut stmt = tx.prepare(
                        "SELECT folder, name, kind FROM folder_attachments
                         WHERE source_id = ?1
                         ORDER BY folder, name",
                    )?;
                    let rows = stmt.query_map(params![source_id], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })?;
                    let mut list = Vec::new();
                    for row in rows {
                        list.push(row?);
                    }
                    list
                };
                let mut by_folder: std::collections::BTreeMap<String, Vec<(String, String)>> =
                    std::collections::BTreeMap::new();
                for (folder, name, kind) in attachment_rows {
                    by_folder.entry(folder).or_default().push((name, kind));
                }
                for (folder, rows) in by_folder {
                    if scanned.contains(folder.as_str()) {
                        continue;
                    }
                    let in_scope = scope.is_empty()
                        || folder == scope
                        || folder
                            .strip_prefix(&scope)
                            .is_some_and(|rest| rest.starts_with('/'));
                    if !in_scope {
                        continue;
                    }
                    if normalized_unreadable.iter().any(|unreadable| {
                        path_within_folder(&folder, unreadable)
                            || path_within_folder(unreadable, &folder)
                    }) {
                        continue;
                    }
                    let nfo_names: Vec<&str> = rows
                        .iter()
                        .filter(|(_, kind)| kind == "nfo")
                        .map(|(name, _)| name.as_str())
                        .collect();
                    attachments_deleted += tx.execute(
                        "DELETE FROM folder_attachments WHERE source_id = ?1 AND folder = ?2",
                        params![source_id, folder],
                    )? as u64;
                    if !nfo_names.is_empty() {
                        let tvshow = nfo_names
                            .iter()
                            .any(|name| name.eq_ignore_ascii_case("tvshow.nfo"));
                        crate::links::reset_auto_match_in_folder(
                            &tx,
                            source_id as u64,
                            &folder,
                            tvshow,
                        )?;
                    }
                }
            }
        }
        tx.execute(
            "UPDATE scans SET status = 'completed', finished_at_epoch_sec = ?1,
                files_seen = ?2
             WHERE id = ?3",
            params![now, files_seen, scan_id as i64],
        )?;
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
        )?;
        let source_state_changed: bool = tx.query_row(
            "SELECT available != 1
                    OR COALESCE(last_scan_status, '') != 'completed'
                    OR last_scan_message IS NOT NULL
             FROM sources WHERE id = ?1",
            params![source_id],
            |row| row.get::<_, i64>(0),
        )? != 0;
        tx.execute(
            "UPDATE sources SET available = 1, last_scan_at_epoch_sec = ?1,
                last_scan_status = 'completed', last_scan_message = NULL
             WHERE id = ?2",
            params![now, source_id],
        )?;
        trim_scans(&tx, source_id)?;
        if moved > 0 || marked > 0 || attachments_deleted > 0 || source_state_changed {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(ScanFinish {
            scan_id,
            source_id: source_id as u64,
            status: ScanStatus::Completed,
            files_seen: files_seen as u64,
            files_marked_missing: marked,
            files_moved: moved,
            empty_scan_skipped,
        })
    }

    /// Removes a file that was encountered in a running scan but must be
    /// ignored (for example a video with a late `.aria2` companion).
    ///
    /// New file rows are deleted; previously known files are removed from the
    /// scan's seen set so finishing treats them as not seen.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn discard_scanned_file(
        &self,
        scan_id: u64,
        locator: &str,
    ) -> Result<DiscardResult, StorageError> {
        validate_relative_path(locator, false)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let row: Option<(i64, i64)> = tx
            .query_row(
                "SELECT f.id, s.is_new
                 FROM files f
                 JOIN scan_seen_files s ON s.file_id = f.id AND s.scan_id = ?2
                 WHERE f.source_id = ?1 AND f.locator = ?3",
                params![source_id, scan_id as i64, locator],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((file_id, is_new)) = row else {
            tx.commit()?;
            return Ok(DiscardResult::NotScanned);
        };
        if is_new != 0 {
            tx.execute("DELETE FROM files WHERE id = ?1", params![file_id])?;
            bump_revision(&tx)?;
            tx.commit()?;
            Ok(DiscardResult::RemovedNew)
        } else {
            tx.execute(
                "DELETE FROM scan_seen_files WHERE scan_id = ?1 AND file_id = ?2",
                params![scan_id as i64, file_id],
            )?;
            tx.commit()?;
            Ok(DiscardResult::MarkedUnseen)
        }
    }

    /// Interrupts a scan (for example when a network share disconnects).
    ///
    /// No file is marked missing and the source is marked unavailable.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn abort_scan(&self, scan_id: u64) -> Result<ScanFinish, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let files_seen: i64 = tx.query_row(
            "SELECT COUNT(*) FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
            |row| row.get(0),
        )?;
        let now = now_epoch_sec();
        tx.execute(
            "UPDATE scans SET status = 'interrupted', finished_at_epoch_sec = ?1,
                files_seen = ?2
             WHERE id = ?3",
            params![now, files_seen, scan_id as i64],
        )?;
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
        )?;
        tx.execute(
            "UPDATE sources SET available = 0, last_scan_at_epoch_sec = ?1,
                last_scan_status = 'interrupted'
             WHERE id = ?2",
            params![now, source_id],
        )?;
        trim_scans(&tx, source_id)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(ScanFinish {
            scan_id,
            source_id: source_id as u64,
            status: ScanStatus::Interrupted,
            files_seen: files_seen as u64,
            files_marked_missing: 0,
            files_moved: 0,
            empty_scan_skipped: false,
        })
    }

    /// Cancels a scan because the user asked to stop it.
    ///
    /// Unlike aborting a disconnected source, cancelling does not change the
    /// source's availability flag. No file is marked missing.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn cancel_scan(&self, scan_id: u64) -> Result<ScanFinish, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let files_seen: i64 = tx.query_row(
            "SELECT COUNT(*) FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
            |row| row.get(0),
        )?;
        let now = now_epoch_sec();
        tx.execute(
            "UPDATE scans SET status = 'interrupted', finished_at_epoch_sec = ?1,
                files_seen = ?2
             WHERE id = ?3",
            params![now, files_seen, scan_id as i64],
        )?;
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
        )?;
        tx.execute(
            "UPDATE sources SET last_scan_at_epoch_sec = ?1,
                last_scan_status = 'interrupted'
             WHERE id = ?2",
            params![now, source_id],
        )?;
        trim_scans(&tx, source_id)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(ScanFinish {
            scan_id,
            source_id: source_id as u64,
            status: ScanStatus::Interrupted,
            files_seen: files_seen as u64,
            files_marked_missing: 0,
            files_moved: 0,
            empty_scan_skipped: false,
        })
    }

    /// Fails a scan with a message. No file is marked missing and the source
    /// is marked unavailable.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn fail_scan(&self, scan_id: u64, message: &str) -> Result<ScanFinish, StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let scan: Option<(i64, String)> = tx
            .query_row(
                "SELECT source_id, status FROM scans WHERE id = ?1",
                params![scan_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (source_id, status) = scan.ok_or(StorageError::NotFound {
            entity: "scan",
            id: scan_id,
        })?;
        if status != "in_progress" {
            return Err(StorageError::InvalidState(format!(
                "scan {scan_id} is not in progress"
            )));
        }
        let files_seen: i64 = tx.query_row(
            "SELECT COUNT(*) FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
            |row| row.get(0),
        )?;
        let now = now_epoch_sec();
        tx.execute(
            "UPDATE scans SET status = 'failed', finished_at_epoch_sec = ?1,
                files_seen = ?2
             WHERE id = ?3",
            params![now, files_seen, scan_id as i64],
        )?;
        tx.execute(
            "DELETE FROM scan_seen_files WHERE scan_id = ?1",
            params![scan_id as i64],
        )?;
        tx.execute(
            "UPDATE sources SET available = 0, last_scan_at_epoch_sec = ?1,
                last_scan_status = 'failed', last_scan_message = ?2
             WHERE id = ?3",
            params![now, message, source_id],
        )?;
        trim_scans(&tx, source_id)?;
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(ScanFinish {
            scan_id,
            source_id: source_id as u64,
            status: ScanStatus::Failed,
            files_seen: files_seen as u64,
            files_marked_missing: 0,
            files_moved: 0,
            empty_scan_skipped: false,
        })
    }
}

#[derive(Clone)]
struct MoveFileRow {
    id: u64,
    locator: String,
    size_bytes: u64,
    modified: Option<i64>,
    missing: bool,
}

fn load_move_rows(
    conn: &Connection,
    sql: &str,
    source_id: i64,
    scan_id: u64,
) -> Result<Vec<MoveFileRow>, StorageError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![source_id, scan_id as i64], |row| {
        Ok(MoveFileRow {
            id: row.get::<_, i64>(0)? as u64,
            locator: row.get(1)?,
            size_bytes: row.get::<_, i64>(2)?.max(0) as u64,
            modified: row.get(3)?,
            missing: row.get::<_, i64>(4)? != 0,
        })
    })?;
    let mut list = Vec::new();
    for row in rows {
        list.push(row?);
    }
    Ok(list)
}

struct Dsu {
    parent: Vec<usize>,
    next: Vec<usize>,
}

impl Dsu {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len).collect(),
            next: (0..len).collect(),
        }
    }
    fn find(&mut self, value: usize) -> usize {
        let mut root = value;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut current = value;
        while self.parent[current] != current {
            let parent = self.parent[current];
            self.parent[current] = root;
            current = parent;
        }
        root
    }
    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
    fn next_unmerged(&mut self, value: usize) -> usize {
        if self.next[value] == value {
            value
        } else {
            let root = self.next_unmerged(self.next[value]);
            self.next[value] = root;
            root
        }
    }
}

fn file_name_of(locator: &str) -> &str {
    crate::util::file_name_of_locator(locator)
}

fn resolve_size_group(
    old_base: &[MoveFileRow],
    old_indices: &[usize],
    new_base: &[MoveFileRow],
    new_indices: &[usize],
    used_new: &mut HashSet<usize>,
    out: &mut Vec<(usize, usize)>,
) -> Vec<usize> {
    let mut old_sorted = old_indices.to_vec();
    old_sorted.sort_by_key(|&index| (old_base[index].modified, old_base[index].id));
    let mut new_sorted = new_indices.to_vec();
    new_sorted.sort_by_key(|&index| (new_base[index].modified, new_base[index].id));
    let mut had_candidate = Vec::new();
    if old_sorted.is_empty() || new_sorted.is_empty() {
        return had_candidate;
    }
    let n_old = old_sorted.len();
    let n_new = new_sorted.len();
    let mut dsu = Dsu::new(n_old + n_new);
    let old_times: Vec<i64> = old_sorted
        .iter()
        .map(|&index| old_base[index].modified.unwrap_or_default())
        .collect();
    for (new_pos, &global_new) in new_sorted.iter().enumerate() {
        let time = new_base[global_new].modified.unwrap_or_default();
        let lo = old_times.partition_point(|value| *value < time - MOVE_TIME_TOLERANCE_SECS);
        let hi = old_times.partition_point(|value| *value <= time + MOVE_TIME_TOLERANCE_SECS);
        if lo < hi {
            had_candidate.push(global_new);
            dsu.union(n_old + new_pos, lo);
            let mut index = dsu.next_unmerged(lo);
            while index + 1 < hi {
                dsu.union(index, index + 1);
                dsu.next[index] = index + 1;
                index = dsu.next_unmerged(index);
            }
        }
    }
    let mut components: std::collections::HashMap<usize, (Vec<usize>, Vec<usize>)> =
        std::collections::HashMap::new();
    for (old_pos, &global_old) in old_sorted.iter().enumerate() {
        let root = dsu.find(old_pos);
        components.entry(root).or_default().0.push(global_old);
    }
    for (new_pos, &global_new) in new_sorted.iter().enumerate() {
        if used_new.contains(&global_new) {
            continue;
        }
        let root = dsu.find(n_old + new_pos);
        if let Some(component) = components.get_mut(&root) {
            component.1.push(global_new);
        }
    }
    for (_, (olds, news)) in components {
        if olds.is_empty() || news.is_empty() {
            continue;
        }
        if olds.len() == 1 && news.len() == 1 {
            if used_new.insert(news[0]) {
                out.push((olds[0], news[0]));
            }
            continue;
        }
        let mut old_name_counts: std::collections::HashMap<&str, Vec<usize>> =
            std::collections::HashMap::new();
        let mut new_name_counts: std::collections::HashMap<&str, Vec<usize>> =
            std::collections::HashMap::new();
        for &old_index in &olds {
            old_name_counts
                .entry(file_name_of(&old_base[old_index].locator))
                .or_default()
                .push(old_index);
        }
        for &new_index in &news {
            new_name_counts
                .entry(file_name_of(&new_base[new_index].locator))
                .or_default()
                .push(new_index);
        }
        for (name, old_list) in old_name_counts {
            if old_list.len() != 1 {
                continue;
            }
            let Some(new_list) = new_name_counts.get(name) else {
                continue;
            };
            if new_list.len() != 1 || used_new.contains(&new_list[0]) {
                continue;
            }
            used_new.insert(new_list[0]);
            out.push((old_list[0], new_list[0]));
        }
    }
    had_candidate
}

#[derive(Default)]
struct SizeMoveGroup {
    old_present: Vec<usize>,
    new_indices: Vec<usize>,
    old_missing: Vec<usize>,
}

fn pair_move_candidates(old_rows: &[MoveFileRow], new_rows: &[MoveFileRow]) -> Vec<MoveCandidate> {
    let min_size = MIN_MOVED_FILE_BYTES;
    let mut by_size: std::collections::HashMap<u64, SizeMoveGroup> =
        std::collections::HashMap::new();
    for (index, old) in old_rows.iter().enumerate() {
        if old.size_bytes >= min_size && old.modified.is_some() {
            let entry = by_size.entry(old.size_bytes).or_default();
            if old.missing {
                entry.old_missing.push(index);
            } else {
                entry.old_present.push(index);
            }
        }
    }
    for (index, new) in new_rows.iter().enumerate() {
        if new.size_bytes >= min_size && new.modified.is_some() {
            by_size
                .entry(new.size_bytes)
                .or_default()
                .new_indices
                .push(index);
        }
    }
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut used_new = HashSet::new();
    for (_, group) in by_size {
        if group.new_indices.is_empty() {
            continue;
        }
        let had_present_candidates = resolve_size_group(
            old_rows,
            &group.old_present,
            new_rows,
            &group.new_indices,
            &mut used_new,
            &mut pairs,
        );
        let blocked_new: HashSet<usize> = had_present_candidates.into_iter().collect();
        let remaining_new: Vec<usize> = group
            .new_indices
            .into_iter()
            .filter(|index| !used_new.contains(index) && !blocked_new.contains(index))
            .collect();
        if !group.old_missing.is_empty() && !remaining_new.is_empty() {
            resolve_size_group(
                old_rows,
                &group.old_missing,
                new_rows,
                &remaining_new,
                &mut used_new,
                &mut pairs,
            );
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
        .into_iter()
        .map(|(old_index, new_index)| {
            let old = &old_rows[old_index];
            let new = &new_rows[new_index];
            MoveCandidate {
                old_file_id: old.id,
                old_locator: old.locator.clone(),
                old_size_bytes: old.size_bytes,
                old_modified_at_epoch_sec: old.modified,
                new_file_id: new.id,
                new_locator: new.locator.clone(),
                new_size_bytes: new.size_bytes,
                new_modified_at_epoch_sec: new.modified,
            }
        })
        .collect()
}

type MoveNewRow = (i64, String, i64, Option<i64>, Option<String>, i64);

fn apply_confirmed_move(
    conn: &Connection,
    scan_id: u64,
    source_id: i64,
    rules: &[velox_model::library::LibraryFolderRule],
    mv: &ConfirmedMove,
    has_play_states: bool,
    has_links: bool,
) -> Result<bool, StorageError> {
    let old: Option<(i64, String, String, i64, i64)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT f.source_id, f.locator, f.match_state, f.in_library,
                    EXISTS (
                        SELECT 1 FROM scan_seen_files s
                        WHERE s.scan_id = ?2 AND s.file_id = f.id
                    )
             FROM files f WHERE f.id = ?1",
        )?;
        stmt.query_row(params![mv.old_file_id as i64, scan_id as i64], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .optional()?
    };
    let Some((old_source, old_locator, old_match_state, old_in_library, old_seen_in_scan)) = old
    else {
        return Ok(false);
    };
    if old_source != source_id || old_seen_in_scan != 0 {
        return Ok(false);
    }
    let new: Option<MoveNewRow> = {
        let mut stmt = conn.prepare_cached(
            "SELECT f.source_id, f.locator, f.size_bytes, f.modified_at_epoch_sec,
                    f.etag, s.is_new
             FROM files f
             JOIN scan_seen_files s ON s.file_id = f.id AND s.scan_id = ?2
             WHERE f.id = ?1",
        )?;
        stmt.query_row(params![mv.new_file_id as i64, scan_id as i64], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .optional()?
    };
    let Some((new_source, new_locator, new_size, new_modified, new_etag, is_new)) = new else {
        return Ok(false);
    };
    if new_source != source_id || is_new == 0 {
        return Ok(false);
    }
    // Keep the more recently played state when both files have one.
    if has_play_states {
        // Keep the more recently played state when both files have one.
        let old_play: Option<(Option<i64>, i64)> = conn
            .query_row(
                "SELECT last_played_at_epoch_sec, updated_at_epoch_sec
                 FROM play_states WHERE file_id = ?1",
                params![mv.old_file_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let new_play: Option<(Option<i64>, i64)> = conn
            .query_row(
                "SELECT last_played_at_epoch_sec, updated_at_epoch_sec
                 FROM play_states WHERE file_id = ?1",
                params![mv.new_file_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some(new_rank) = new_play {
            let new_wins = match old_play {
                None => true,
                Some(old_rank) => {
                    (new_rank.0.unwrap_or(i64::MIN), new_rank.1)
                        > (old_rank.0.unwrap_or(i64::MIN), old_rank.1)
                }
            };
            // One file's state under another id: nothing the user did.
            crate::sync::muted(conn, || {
                if new_wins {
                    conn.execute(
                        "DELETE FROM play_states WHERE file_id = ?1",
                        params![mv.old_file_id as i64],
                    )?;
                    conn.execute(
                        "UPDATE play_states SET file_id = ?1 WHERE file_id = ?2",
                        params![mv.old_file_id as i64, mv.new_file_id as i64],
                    )?;
                    crate::sync::move_queued_progress(conn, mv.new_file_id, mv.old_file_id)?;
                } else {
                    conn.execute(
                        "DELETE FROM play_states WHERE file_id = ?1",
                        params![mv.new_file_id as i64],
                    )?;
                }
                Ok(())
            })?;
        }
    }
    let folder = folder_of_locator(&new_locator);
    let included = effective_rule_for_path(rules, folder).included as i64;
    conn.prepare_cached("DELETE FROM files WHERE id = ?1")?
        .execute(params![mv.new_file_id as i64])?;
    conn.prepare_cached(
        "UPDATE files SET
            locator = ?1, folder = ?2,
            size_bytes = ?3, modified_at_epoch_sec = ?4, etag = ?5,
            missing_since_epoch_sec = NULL, seen_in_scan = 1,
            in_library = ?6
         WHERE id = ?7",
    )?
    .execute(params![
        new_locator,
        folder,
        new_size,
        new_modified,
        new_etag,
        included,
        mv.old_file_id as i64,
    ])?;
    if old_match_state == "auto" || old_match_state == "ignored" {
        crate::links::reset_auto_match_for_moved_file(conn, mv.old_file_id)?;
    }
    conn.prepare_cached(
        "INSERT OR REPLACE INTO scan_seen_files (scan_id, file_id, is_new)
         VALUES (?1, ?2, 0)",
    )?
    .execute(params![scan_id as i64, mv.old_file_id as i64])?;
    if has_links
        && (old_locator != new_locator
            || old_in_library != included
            || old_match_state == "auto"
            || old_match_state == "ignored")
    {
        crate::links::recompute_added_for_file(conn, mv.old_file_id)?;
    }
    Ok(true)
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
