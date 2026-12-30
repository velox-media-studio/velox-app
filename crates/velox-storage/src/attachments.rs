use crate::util::{bump_revision, normalize_folder_path};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension};
use velox_model::library::{AttachmentKind, FolderAttachment};

fn attachment_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FolderAttachment> {
    let kind_raw: String = row.get(1)?;
    let kind = AttachmentKind::from_db_str(&kind_raw).ok_or_else(|| {
        crate::util::invalid_column(1, format!("unknown attachment kind {kind_raw}"))
    })?;
    Ok(FolderAttachment {
        name: row.get(0)?,
        kind,
        size_bytes: row.get::<_, i64>(2)?.max(0) as u64,
        modified_at_epoch_sec: row.get(3)?,
        etag: row.get(4)?,
    })
}

fn load_attachments(
    conn: &Connection,
    source_id: u64,
    folder: &str,
) -> Result<Vec<FolderAttachment>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT name, kind, size_bytes, modified_at_epoch_sec, etag
         FROM folder_attachments
         WHERE source_id = ?1 AND folder = ?2
         ORDER BY name ASC",
    )?;
    let rows = stmt.query_map(params![source_id as i64, folder], attachment_from_row)?;
    let mut list = Vec::new();
    for row in rows {
        list.push(row?);
    }
    Ok(list)
}

fn nfo_signature(
    attachments: &[FolderAttachment],
) -> std::collections::BTreeMap<String, (u64, Option<i64>, Option<String>)> {
    let mut map = std::collections::BTreeMap::new();
    for item in attachments {
        if item.kind == AttachmentKind::Nfo {
            map.insert(
                item.name.to_lowercase(),
                (
                    item.size_bytes,
                    item.modified_at_epoch_sec,
                    item.etag.clone(),
                ),
            );
        }
    }
    map
}

impl VeloxDatabase {
    /// Reads companion files stored for one folder of a source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_folder_attachments(
        &self,
        source_id: u64,
        folder: &str,
    ) -> Result<Vec<FolderAttachment>, StorageError> {
        let folder = normalize_folder_path(folder)?;
        let conn = self.read_conn()?;
        load_attachments(&conn, source_id, &folder)
    }

    /// Replaces all companion files of one folder.
    ///
    /// Identical contents are a no-op that does not bump the library
    /// revision. When any NFO file was added, removed or changed, automatic
    /// file matches in that folder return to pending; a changed `tvshow.nfo`
    /// covers the folder and all descendant folders. Manual matches are never
    /// changed. Returns true when the stored attachments changed.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn replace_folder_attachments(
        &self,
        source_id: u64,
        folder: &str,
        attachments: &[FolderAttachment],
    ) -> Result<bool, StorageError> {
        let folder = normalize_folder_path(folder)?;
        let mut normalized: Vec<FolderAttachment> = attachments.to_vec();
        normalized.sort_by(|a, b| a.name.cmp(&b.name));
        normalized.dedup_by(|a, b| a.name == b.name);
        // Check without taking the write lock when nothing changed.
        {
            let conn = self.read_conn()?;
            let existing = load_attachments(&conn, source_id, &folder)?;
            if existing == normalized {
                return Ok(false);
            }
        }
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
        let old = load_attachments(&tx, source_id, &folder)?;
        if old == normalized {
            tx.commit()?;
            return Ok(false);
        }
        let old_nfos = nfo_signature(&old);
        let new_nfos = nfo_signature(&normalized);
        let nfos_changed = old_nfos != new_nfos;
        let tvshow_changed =
            nfos_changed && (old_nfos.get("tvshow.nfo") != new_nfos.get("tvshow.nfo"));
        tx.execute(
            "DELETE FROM folder_attachments WHERE source_id = ?1 AND folder = ?2",
            params![source_id as i64, folder],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO folder_attachments (
                    source_id, folder, name, kind, size_bytes,
                    modified_at_epoch_sec, etag
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for item in &normalized {
                stmt.execute(params![
                    source_id as i64,
                    folder,
                    item.name,
                    item.kind.as_str(),
                    item.size_bytes as i64,
                    item.modified_at_epoch_sec,
                    item.etag,
                ])?;
            }
        }
        if nfos_changed {
            crate::links::reset_auto_match_in_folder(&tx, source_id, &folder, tvshow_changed)?;
        }
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(true)
    }
}
