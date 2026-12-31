//! Pictures on disk: `<cache>/previews/<source>/<key>/<time>_<until>.jpg`.
//!
//! The key is a hash, so no file name shows in the tree. A film is the unit of
//! eviction: the one used longest ago goes first, and whole.

use crate::encode::jpeg_size;
use crate::lock;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Most bytes the pictures of all films may take on disk.
pub const DISK_LIMIT: u64 = 200 * 1024 * 1024;
/// A picture this big is not one we wrote.
const MAX_PICTURE_BYTES: u64 = 4 * 1024 * 1024;
/// Its modification time says when the film was last used.
const USED: &str = "used";

/// Which file the pictures belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewIdentity {
    /// Groups the films of one source, so they can be removed together.
    pub source: String,
    pub path: String,
    pub size: u64,
    pub modified: Option<i64>,
}

/// A picture read back from disk.
#[derive(Debug, Clone)]
pub struct StoredPicture {
    pub time_ms: u64,
    pub until_ms: u64,
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// The pictures of every film under one cache directory.
#[derive(Debug)]
pub struct PreviewCache {
    root: PathBuf,
    limit: u64,
    /// Bytes on disk, once counted.
    total: Mutex<Option<u64>>,
}

impl PreviewCache {
    pub fn new(cache_dir: &Path) -> Arc<Self> {
        Self::with_limit(cache_dir, DISK_LIMIT)
    }

    pub fn with_limit(cache_dir: &Path, limit: u64) -> Arc<Self> {
        Arc::new(Self {
            root: cache_dir.join("previews"),
            limit,
            total: Mutex::new(None),
        })
    }

    pub fn size(&self) -> u64 {
        self.films().iter().map(|film| film.bytes).sum()
    }

    pub fn clear(&self) {
        let mut total = lock(&self.total);
        let _ = fs::remove_dir_all(&self.root);
        *total = None;
    }

    pub fn remove_source(&self, source: &str) {
        let mut total = lock(&self.total);
        let _ = fs::remove_dir_all(self.root.join(directory_name(source)));
        *total = None;
    }

    pub fn film(self: &Arc<Self>, identity: &PreviewIdentity) -> Film {
        let mut hash = Sha256::new();
        hash.update(identity.path.as_bytes());
        hash.update([0]);
        hash.update(identity.size.to_le_bytes());
        hash.update(identity.modified.unwrap_or(i64::MIN).to_le_bytes());
        let key: String = hash.finalize()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Film {
            cache: Arc::clone(self),
            dir: self.root.join(directory_name(&identity.source)).join(key),
            stored: BTreeMap::new(),
            memory_only: false,
        }
    }

    fn films(&self) -> Vec<FilmOnDisk> {
        let mut films = Vec::new();
        for source in directories(&self.root) {
            for dir in directories(&source) {
                let bytes = entries(&dir)
                    .filter(|path| path.extension().is_some_and(|ext| ext == "jpg"))
                    .filter_map(|path| fs::metadata(path).ok())
                    .map(|meta| meta.len())
                    .sum();
                let used = fs::metadata(dir.join(USED))
                    .and_then(|meta| meta.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                films.push(FilmOnDisk { dir, bytes, used });
            }
        }
        films
    }

    /// Counts `added` new bytes and makes room, sparing the film at `keep`.
    /// `false` when it alone is over the limit.
    fn make_room(&self, added: u64, keep: &Path) -> bool {
        let mut total = lock(&self.total);
        let mut bytes = match *total {
            Some(bytes) => bytes + added,
            None => self.films().iter().map(|film| film.bytes).sum(),
        };
        if bytes > self.limit {
            let mut films = self.films();
            bytes = films.iter().map(|film| film.bytes).sum();
            films.sort_by_key(|film| film.used);
            for film in films {
                if bytes <= self.limit {
                    break;
                }
                if film.dir != keep && fs::remove_dir_all(&film.dir).is_ok() {
                    bytes = bytes.saturating_sub(film.bytes);
                }
            }
        }
        *total = Some(bytes);
        bytes <= self.limit
    }
}

struct FilmOnDisk {
    dir: PathBuf,
    bytes: u64,
    used: SystemTime,
}

/// The pictures of one film on disk.
#[derive(Debug)]
pub struct Film {
    cache: Arc<PreviewCache>,
    dir: PathBuf,
    /// Time to until of the files written or read.
    stored: BTreeMap<u64, u64>,
    /// Set once the disk refuses a picture.
    memory_only: bool,
}

impl Film {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Reads what is there. Damaged, empty and half written files are removed.
    pub fn load(&mut self) -> Vec<StoredPicture> {
        let mut found = Vec::new();
        for path in entries(&self.dir) {
            if path.file_name().is_some_and(|name| name == USED) {
                continue;
            }
            match read_picture(&path) {
                Some(picture) => {
                    self.stored.insert(picture.time_ms, picture.until_ms);
                    found.push(picture);
                }
                None => {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        if !found.is_empty() {
            self.mark_used();
        }
        found
    }

    /// Keeps a picture. A failure only costs the copy on disk.
    pub fn store(&mut self, time_ms: u64, until_ms: u64, jpeg: &[u8]) {
        if self.memory_only {
            return;
        }
        if self.write(time_ms, until_ms, jpeg).is_err() {
            // No path or error text: either could name the user's files.
            tracing::warn!("preview picture not written; keeping the rest in memory");
            self.memory_only = true;
            return;
        }
        self.mark_used();
        if !self.cache.make_room(jpeg.len() as u64, &self.dir) {
            self.memory_only = true;
        }
    }

    fn write(&mut self, time_ms: u64, until_ms: u64, jpeg: &[u8]) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let name = self.dir.join(format!("{time_ms}_{until_ms}.jpg"));
        let partial = name.with_extension("tmp");
        let written = fs::File::create(&partial)
            .and_then(|mut file| file.write_all(jpeg))
            .and_then(|()| fs::rename(&partial, &name));
        if let Err(error) = written {
            let _ = fs::remove_file(&partial);
            return Err(error);
        }
        if let Some(old) = self.stored.insert(time_ms, until_ms) {
            if old != until_ms {
                let _ = fs::remove_file(self.dir.join(format!("{time_ms}_{old}.jpg")));
            }
        }
        Ok(())
    }

    fn mark_used(&self) {
        let marked = fs::File::create(self.dir.join(USED))
            .and_then(|file| file.set_modified(SystemTime::now()));
        if marked.is_err() {
            tracing::debug!("preview cache use not recorded");
        }
    }
}

fn read_picture(path: &Path) -> Option<StoredPicture> {
    let name = path.file_name()?.to_str()?.strip_suffix(".jpg")?;
    let (time, until) = name.split_once('_')?;
    let (time_ms, until_ms) = (time.parse().ok()?, until.parse().ok()?);
    let length = fs::metadata(path).ok()?.len();
    if length > MAX_PICTURE_BYTES {
        return None;
    }
    let jpeg = fs::read(path).ok()?;
    let (width, height) = jpeg_size(&jpeg)?;
    Some(StoredPicture {
        time_ms,
        until_ms,
        jpeg,
        width,
        height,
    })
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
}

fn directories(dir: &Path) -> impl Iterator<Item = PathBuf> {
    entries(dir).filter(|path| path.is_dir())
}

/// A source name as one safe directory name.
fn directory_name(source: &str) -> String {
    let plain = !source.is_empty()
        && source.len() <= 64
        && source
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if plain {
        source.to_string()
    } else {
        let hash = Sha256::digest(source.as_bytes());
        hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings page clears through a cache of its own while a player
    /// keeps writing through another one.
    #[test]
    fn a_clear_from_outside_leaves_the_count_right() {
        let root = std::env::temp_dir().join(format!("velox-preview-clear-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let player = PreviewCache::with_limit(&root, 250);
        let identity = |path: &str| PreviewIdentity {
            source: "local".into(),
            path: path.into(),
            size: 1,
            modified: None,
        };
        let picture = [7u8; 100];
        let mut first = player.film(&identity("first"));
        let mut second = player.film(&identity("second"));
        first.store(0, 1, &picture);
        second.store(0, 1, &picture);

        PreviewCache::new(&root).clear();
        assert_eq!(player.size(), 0);

        // Under the limit on disk, so both films stay although the writing
        // cache had counted past it.
        first.store(10, 11, &picture);
        second.store(10, 11, &picture);
        assert_eq!(player.size(), 200);
        assert!(!first.memory_only && !second.memory_only);
        let _ = fs::remove_dir_all(&root);
    }
}
