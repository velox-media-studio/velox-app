//! What the artwork cache and local artwork discovery need from the database.
//!
//! Recording a cached file never bumps the library revision: a page asks for
//! dozens of images and must not reload after each one.

use std::collections::{BTreeMap, HashSet};

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use velox_model::library::{
    ArtworkEpisode, ArtworkVideo, FolderAttachment, ImageRecord, SidecarImage,
};

use crate::images::{image_from_row, IMAGE_COLUMNS};
use crate::util::{bump_revision, image_kind_str, now_epoch_sec};
use crate::{StorageError, VeloxDatabase};

/// The image rows a fetched file belongs to.
#[derive(Debug, Clone, Copy)]
pub enum CacheTarget<'a> {
    /// Every row with this remote URL.
    Remote(&'a str),
    /// Every row showing this version of a source file.
    Sidecar(&'a velox_model::library::SidecarFile),
}

/// A file that is now in the cache.
#[derive(Debug, Clone, Copy)]
pub struct CachedFile<'a> {
    pub relative_path: &'a str,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
    pub covers_width: u32,
}

/// The image files of a source by folder.
type Folders = BTreeMap<String, Vec<FolderAttachment>>;

/// An existing local image row.
struct Row {
    id: i64,
    image: SidecarImage,
}

impl Row {
    fn same_file(&self, wanted: &SidecarImage) -> bool {
        self.image.size_bytes == wanted.size_bytes
            && self.image.modified_at_epoch_sec == wanted.modified_at_epoch_sec
            && self.image.etag == wanted.etag
    }
}

fn load_videos(conn: &Connection, source_id: u64) -> Result<Vec<ArtworkVideo>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT f.id, f.folder, f.locator, mf.movie_id,
                e.id, e.season_id, e.season_number, e.show_id
         FROM library_files f
         LEFT JOIN movie_files mf ON mf.file_id = f.id
         LEFT JOIN episode_files ef ON ef.file_id = f.id
         LEFT JOIN episodes e ON e.id = ef.episode_id
         WHERE f.source_id = ?1 AND f.match_state != 'ignored'
         ORDER BY f.id, e.id",
    )?;
    let mut rows = stmt.query(params![source_id as i64])?;
    let mut videos: Vec<ArtworkVideo> = Vec::new();
    let mut last = None;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if last != Some(id) {
            last = Some(id);
            let locator: String = row.get(2)?;
            videos.push(ArtworkVideo {
                folder: row.get(1)?,
                name: locator.rsplit('/').next().unwrap_or_default().to_string(),
                movie_id: row.get::<_, Option<i64>>(3)?.map(|v| v as u64),
                episodes: Vec::new(),
            });
        }
        if let (Some(episode), Some(video)) = (row.get::<_, Option<i64>>(4)?, videos.last_mut()) {
            video.episodes.push(ArtworkEpisode {
                episode_id: episode as u64,
                season_id: row.get::<_, i64>(5)? as u64,
                season_number: row.get::<_, i64>(6)?.max(0) as u32,
                show_id: row.get::<_, i64>(7)? as u64,
            });
        }
    }
    Ok(videos)
}

fn load_image_files(conn: &Connection, source_id: u64) -> Result<Folders, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT folder, name, size_bytes, modified_at_epoch_sec, etag
         FROM folder_attachments
         WHERE source_id = ?1 AND kind = 'image'
         ORDER BY folder, name",
    )?;
    let mut rows = stmt.query(params![source_id as i64])?;
    let mut folders = Folders::new();
    while let Some(row) = rows.next()? {
        folders
            .entry(row.get(0)?)
            .or_default()
            .push(FolderAttachment {
                name: row.get(1)?,
                kind: velox_model::library::AttachmentKind::Image,
                size_bytes: row.get::<_, i64>(2)?.max(0) as u64,
                modified_at_epoch_sec: row.get(3)?,
                etag: row.get(4)?,
            });
    }
    Ok(folders)
}

fn load_sidecar_rows(conn: &Connection, source_id: u64) -> Result<Vec<Row>, StorageError> {
    let sql = format!("SELECT {IMAGE_COLUMNS}, sidecar_rank FROM images WHERE source_id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![source_id as i64], |row| {
        Ok((image_from_row(row)?, row.get::<_, i64>("sidecar_rank")?))
    })?;
    let mut list = Vec::new();
    for row in rows {
        let (record, rank) = row?;
        let Some(file) = record.sidecar else { continue };
        list.push(Row {
            id: record.id as i64,
            image: SidecarImage {
                owner: record.owner,
                kind: record.kind,
                path: file.path,
                size_bytes: file.size_bytes,
                modified_at_epoch_sec: file.modified_at_epoch_sec,
                etag: file.etag,
                rank: rank.max(0) as u32,
            },
        });
    }
    Ok(list)
}

/// The row changes that turn what is stored into what was found.
struct Changes {
    delete: Vec<i64>,
    insert: Vec<SidecarImage>,
    rerank: Vec<(i64, u32)>,
}

impl Changes {
    fn between(old: Vec<Row>, mut wanted: Vec<SidecarImage>) -> Self {
        let mut changes = Self {
            delete: Vec::new(),
            insert: Vec::new(),
            rerank: Vec::new(),
        };
        let key = |image: &SidecarImage| {
            (
                image.owner.owner_type(),
                image.owner.owner_id(),
                image_kind_str(image.kind),
                image.path.clone(),
            )
        };
        // The best rank wins when two videos point at the same file.
        wanted.sort_by_key(|image| (key(image), image.rank));
        wanted.dedup_by_key(|image| key(image));
        let mut wanted: BTreeMap<_, _> = wanted.into_iter().map(|i| (key(&i), i)).collect();
        for row in old {
            match wanted.remove(&key(&row.image)) {
                Some(image) if row.same_file(&image) => {
                    if image.rank != row.image.rank {
                        changes.rerank.push((row.id, image.rank));
                    }
                }
                // A replaced file gets a new id, so ids always mean one picture.
                Some(image) => {
                    changes.delete.push(row.id);
                    changes.insert.push(image);
                }
                None => changes.delete.push(row.id),
            }
        }
        changes.insert.extend(wanted.into_values());
        changes.insert.sort_by_key(|image| image.rank);
        changes
    }

    fn is_empty(&self) -> bool {
        self.delete.is_empty() && self.insert.is_empty() && self.rerank.is_empty()
    }
}

impl VeloxDatabase {
    /// Makes the local images of a source match what `plan` finds among its
    /// library videos and image files. Returns true, and bumps the library
    /// revision, only when something changed.
    ///
    /// `plan` may run twice and must not touch the database.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn sync_sidecar_images(
        &self,
        source_id: u64,
        plan: impl Fn(&[ArtworkVideo], &Folders) -> Vec<SidecarImage>,
    ) -> Result<bool, StorageError> {
        let changes = |conn: &Connection| -> Result<Changes, StorageError> {
            let videos = load_videos(conn, source_id)?;
            let folders = load_image_files(conn, source_id)?;
            let wanted = if folders.is_empty() {
                Vec::new()
            } else {
                plan(&videos, &folders)
            };
            Ok(Changes::between(
                load_sidecar_rows(conn, source_id)?,
                wanted,
            ))
        };
        // Check without taking the write lock when nothing changed.
        if changes(&*self.read_conn()?)?.is_empty() {
            return Ok(false);
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let changes = changes(&tx)?;
        if changes.is_empty() {
            return Ok(false);
        }
        for id in &changes.delete {
            tx.execute("DELETE FROM images WHERE id = ?1", params![id])?;
        }
        for (id, rank) in &changes.rerank {
            tx.execute(
                "UPDATE images SET sidecar_rank = ?1 WHERE id = ?2",
                params![rank, id],
            )?;
        }
        let now = now_epoch_sec();
        for image in &changes.insert {
            tx.execute(
                "INSERT INTO images (
                    owner_type, owner_id, kind, last_used_at_epoch_sec, created_at_epoch_sec,
                    source_id, source_path, source_size_bytes, source_modified_at_epoch_sec,
                    source_etag, sidecar_rank
                 ) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    image.owner.owner_type(),
                    image.owner.owner_id() as i64,
                    image_kind_str(image.kind),
                    now,
                    source_id as i64,
                    image.path,
                    image.size_bytes as i64,
                    image.modified_at_epoch_sec,
                    image.etag,
                    image.rank,
                ],
            )?;
        }
        bump_revision(&tx)?;
        tx.commit()?;
        Ok(true)
    }

    /// The image with `image_id` followed by the others of the same owner and
    /// kind that may stand in for it, best first. Empty when the id is unknown.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn image_candidates(&self, image_id: u64) -> Result<Vec<ImageRecord>, StorageError> {
        let conn = self.image_read_conn()?;
        let sql = format!(
            "SELECT {IMAGE_COLUMNS} FROM images
             WHERE (owner_type, owner_id, kind) =
                   (SELECT owner_type, owner_id, kind FROM images WHERE id = ?1)
             ORDER BY id != ?1,
                      CASE WHEN remote_url IS NOT NULL THEN 1
                           WHEN sidecar_rank >= 1000 THEN 2 ELSE 0 END,
                      sidecar_rank, created_at_epoch_sec, id"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![image_id as i64], image_from_row)?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        // The requested row sorts first; without it the id is gone.
        if list.first().is_some_and(|first| first.id != image_id) {
            list.clear();
        }
        Ok(list)
    }

    /// Points the target's rows at a cached file, unless they already hold one
    /// good for a wider request. Returns the files no row uses any more, which
    /// the caller should delete. Does not bump the library revision.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn record_cached_image(
        &self,
        target: CacheTarget<'_>,
        file: CachedFile<'_>,
    ) -> Result<Vec<String>, StorageError> {
        let (condition, keys): (&str, Vec<Value>) = match target {
            CacheTarget::Remote(url) => ("remote_url = ?1", vec![Value::Text(url.into())]),
            CacheTarget::Sidecar(source) => (
                "source_id = ?1 AND source_path = ?2 AND source_size_bytes IS ?3
                 AND source_modified_at_epoch_sec IS ?4 AND source_etag IS ?5",
                vec![
                    Value::Integer(source.source_id as i64),
                    Value::Text(source.path.clone()),
                    Value::Integer(source.size_bytes as i64),
                    source
                        .modified_at_epoch_sec
                        .map_or(Value::Null, Value::Integer),
                    source.etag.clone().map_or(Value::Null, Value::Text),
                ],
            ),
        };
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let next = keys.len() + 1;
        let replaceable =
            format!("{condition} AND (local_path IS NULL OR IFNULL(covers_width, 0) <= ?{next})");
        let mut values = keys;
        values.push(Value::Integer(i64::from(file.covers_width)));
        let old: Vec<String> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT DISTINCT local_path FROM images
                 WHERE {replaceable} AND local_path IS NOT NULL"
            ))?;
            let rows = stmt.query_map(params_from_iter(values.iter()), |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let start = values.len();
        let sql = format!(
            "UPDATE images SET local_path = ?{}, width = ?{}, height = ?{}, size_bytes = ?{},
                 covers_width = ?{next}, last_used_at_epoch_sec = ?{}
             WHERE {replaceable}",
            start + 1,
            start + 2,
            start + 3,
            start + 4,
            start + 5,
        );
        values.extend([
            Value::Text(file.relative_path.into()),
            Value::Integer(i64::from(file.width)),
            Value::Integer(i64::from(file.height)),
            Value::Integer(file.size_bytes as i64),
            Value::Integer(now_epoch_sec()),
        ]);
        tx.execute(&sql, params_from_iter(values.iter()))?;
        let mut unused = Vec::new();
        for path in old {
            let used: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM images WHERE local_path = ?1 LIMIT 1",
                    params![path],
                    |row| row.get(0),
                )
                .optional()?;
            if used.is_none() {
                unused.push(path);
            }
        }
        tx.commit()?;
        Ok(unused)
    }

    /// Forgets a cached file that is no longer on disk. Does not bump the
    /// library revision.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn forget_cached_file(&self, relative_path: &str) -> Result<(), StorageError> {
        self.write_conn()?.execute(
            "UPDATE images SET local_path = NULL, size_bytes = 0, covers_width = NULL
             WHERE local_path = ?1 AND user_generated = 0",
            params![relative_path],
        )?;
        Ok(())
    }

    /// Forgets every cached file except user-generated ones. Does not bump the
    /// library revision.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn forget_all_cached_files(&self) -> Result<(), StorageError> {
        self.write_conn()?.execute(
            "UPDATE images SET local_path = NULL, size_bytes = 0, covers_width = NULL
             WHERE local_path IS NOT NULL AND user_generated = 0",
            [],
        )?;
        Ok(())
    }

    /// Cached files of user-generated images, which the cache must leave alone.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn user_image_paths(&self) -> Result<HashSet<String>, StorageError> {
        let conn = self.image_read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT local_path FROM images WHERE local_path IS NOT NULL AND user_generated = 1",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Writes several last-used times in one transaction. Does not bump the
    /// library revision.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn touch_images(&self, used: &[(u64, i64)]) -> Result<(), StorageError> {
        if used.is_empty() {
            return Ok(());
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        {
            let mut stmt =
                tx.prepare("UPDATE images SET last_used_at_epoch_sec = ?1 WHERE id = ?2")?;
            for (id, at) in used {
                stmt.execute(params![at, *id as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}
