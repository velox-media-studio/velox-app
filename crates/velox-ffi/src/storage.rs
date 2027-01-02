//! What the app keeps on the device, by kind, for the storage settings page.
//!
//! One walk over every folder the app owns sorts each file into the most
//! specific kind it belongs to, so nothing is counted twice and what no kind
//! claims shows up as Other. Needs no open core.

use std::path::{Path, PathBuf};

use velox_storage::{database_files, database_usage};

/// Where the app keeps its files. Paths that do not exist are left out.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiStoragePlaces {
    /// As given to the core.
    pub database_path: String,
    /// As given to the core: pictures and offline folder listings.
    pub core_cache_dir: String,
    /// As given to the player: seek bar pictures and subtitles.
    pub player_cache_dir: String,
    /// The installed app itself: the bundle, or the packages and native
    /// libraries.
    pub app_paths: Vec<String>,
    /// Files the user put into the app's own folder, where there is one.
    pub documents_dir: Option<String>,
    /// Every other folder the app owns.
    pub data_dirs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiStorageKind {
    App,
    Database,
    /// Posters, backdrops and stills.
    Images,
    /// Folder contents kept for browsing while a source is offline.
    FolderListings,
    /// Seek bar pictures.
    Previews,
    /// Subtitles fetched or converted for playback.
    Subtitles,
    Documents,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStorageItem {
    pub kind: FfiStorageKind,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDatabaseTable {
    pub name: String,
    /// The table and its indexes.
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDatabaseUsage {
    pub file_bytes: u64,
    /// The write-ahead log.
    pub wal_bytes: u64,
    /// The shared-memory index and a rollback journal.
    pub other_bytes: u64,
    /// Empty pages inside the main file, reused before it grows.
    pub free_bytes: u64,
    /// Largest first. Empty when the contents could not be read.
    pub tables: Vec<FfiDatabaseTable>,
    /// The file sizes are right, but the contents could not be read.
    pub unreadable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStorageUsage {
    /// Every kind in a fixed order, Documents only where there is such a
    /// folder, Other last.
    pub items: Vec<FfiStorageItem>,
    pub total_bytes: u64,
    pub database: FfiDatabaseUsage,
}

/// Walks every folder of `places`. Blocks for as long as that takes, so call it
/// off the main thread.
#[uniffi::export]
pub fn storage_usage(places: FfiStoragePlaces) -> FfiStorageUsage {
    // The walk finds the database files too, so the items add up to the total
    // even if a write lands between the two readings.
    let items = measure(&places);
    let (db, result) = database_usage(Path::new(&places.database_path));
    if let Err(error) = &result {
        tracing::debug!(%error, "database contents not measured");
    }
    FfiStorageUsage {
        total_bytes: items.iter().map(|i| i.bytes).sum(),
        items,
        database: FfiDatabaseUsage {
            file_bytes: db.file_bytes,
            wal_bytes: db.wal_bytes,
            other_bytes: db.other_bytes,
            free_bytes: db.free_bytes,
            tables: db
                .tables
                .into_iter()
                .map(|t| FfiDatabaseTable {
                    name: t.name,
                    bytes: t.bytes,
                })
                .collect(),
            unreadable: result.is_err(),
        },
    }
}

const ORDER: [FfiStorageKind; 8] = [
    FfiStorageKind::App,
    FfiStorageKind::Database,
    FfiStorageKind::Images,
    FfiStorageKind::FolderListings,
    FfiStorageKind::Previews,
    FfiStorageKind::Subtitles,
    FfiStorageKind::Documents,
    FfiStorageKind::Other,
];

/// A path and the kind of everything under it.
struct Rule {
    path: PathBuf,
    kind: FfiStorageKind,
}

fn rules(places: &FfiStoragePlaces) -> Vec<Rule> {
    let core = PathBuf::from(&places.core_cache_dir);
    let player = PathBuf::from(&places.player_cache_dir);
    let mut list: Vec<(PathBuf, FfiStorageKind)> = database_files(Path::new(&places.database_path))
        .into_iter()
        .map(|p| (p, FfiStorageKind::Database))
        .collect();
    list.extend([
        // `velox_core::VeloxCore::open_with`.
        (core.join("images"), FfiStorageKind::Images),
        // `velox_preview::PreviewCache`.
        (player.join("previews"), FfiStorageKind::Previews),
        // `velox_session::subtitles::cache_subdir`.
        (player.join("subtitles"), FfiStorageKind::Subtitles),
        // The rest of the core's cache is the folder listing cache of
        // `velox_sources::cache::DirectoryCache`.
        (core, FfiStorageKind::FolderListings),
    ]);
    // `velox_session::shader_cache`, cleared along with the images. Android
    // does not clear it there, so it stays with the rest.
    if cfg!(not(target_os = "android")) {
        list.push((player.join("shaders"), FfiStorageKind::Images));
    }
    if let Some(dir) = &places.documents_dir {
        list.push((PathBuf::from(dir), FfiStorageKind::Documents));
    }
    list.extend(
        places
            .app_paths
            .iter()
            .map(|p| (PathBuf::from(p), FfiStorageKind::App)),
    );
    let mut rules: Vec<Rule> = list
        .into_iter()
        .filter(|(p, _)| !p.as_os_str().is_empty())
        .filter_map(|(p, kind)| {
            Some(Rule {
                path: std::fs::canonicalize(p).ok()?,
                kind,
            })
        })
        .collect();
    // The deepest path decides, so that the images folder wins over the cache
    // folder around it.
    rules.sort_by_key(|r| std::cmp::Reverse(r.path.components().count()));
    rules
}

fn measure(places: &FfiStoragePlaces) -> Vec<FfiStorageItem> {
    let rules = rules(places);
    let mut roots: Vec<PathBuf> = places
        .data_dirs
        .iter()
        .map(PathBuf::from)
        .chain(rules.iter().map(|r| r.path.clone()))
        .filter(|p| !p.as_os_str().is_empty())
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .collect();
    roots.sort();
    roots.dedup();
    // A root inside another is walked with it.
    let outer: Vec<PathBuf> = roots
        .iter()
        .filter(|r| !roots.iter().any(|o| o != *r && r.starts_with(o)))
        .cloned()
        .collect();

    let mut items: Vec<FfiStorageItem> = ORDER
        .iter()
        .filter(|k| **k != FfiStorageKind::Documents || places.documents_dir.is_some())
        .map(|&kind| FfiStorageItem {
            kind,
            bytes: 0,
            files: 0,
        })
        .collect();
    for root in outer {
        walk(&root, &mut |path, bytes| {
            let kind = rules
                .iter()
                .find(|r| path.starts_with(&r.path))
                .map_or(FfiStorageKind::Other, |r| r.kind);
            if let Some(item) = items.iter_mut().find(|i| i.kind == kind) {
                item.bytes += bytes;
                item.files += 1;
            }
        });
    }
    items
}

/// Calls `found` for every file under `root`, or for `root` itself when it is
/// a file. Links are not followed; unreadable folders are skipped.
fn walk(root: &Path, found: &mut dyn FnMut(&Path, u64)) {
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&path) {
                pending.extend(entries.flatten().map(|e| e.path()));
            }
        } else if meta.is_file() {
            found(&path, meta.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("velox-storage-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, relative: &str, bytes: usize) -> String {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, vec![0u8; bytes]).unwrap();
            path.to_string_lossy().into_owned()
        }

        fn path(&self, relative: &str) -> String {
            self.0.join(relative).to_string_lossy().into_owned()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn bytes(usage: &FfiStorageUsage, kind: FfiStorageKind) -> Option<u64> {
        usage.items.iter().find(|i| i.kind == kind).map(|i| i.bytes)
    }

    /// The layout of the phone apps: both caches inside the data folder.
    fn places(dir: &Dir) -> FfiStoragePlaces {
        FfiStoragePlaces {
            database_path: dir.path("data/files/velox.db"),
            core_cache_dir: dir.path("data/cache/velox"),
            player_cache_dir: dir.path("data/cache/velox-player"),
            app_paths: vec![dir.path("app/base.apk"), dir.path("app/lib")],
            documents_dir: None,
            data_dirs: vec![dir.path("data")],
        }
    }

    #[test]
    fn every_file_goes_to_the_deepest_kind_once() {
        let dir = Dir::new("kinds");
        dir.file("data/files/velox.db", 4096);
        dir.file("data/files/velox.db-wal", 100);
        dir.file("data/files/velox.db-shm", 10);
        dir.file("data/files/folders.json", 7);
        dir.file("data/cache/velox/images/ab/poster.jpg", 1000);
        dir.file("data/cache/velox/images/cd/still.jpg", 500);
        dir.file("data/cache/velox/3/listing", 30);
        dir.file("data/cache/velox-player/previews/x.jpg", 200);
        dir.file("data/cache/velox-player/subtitles/s.ass", 20);
        dir.file("data/cache/velox-player/mpv.log", 3);
        dir.file("data/cache/mpv/fonts.conf", 5);
        dir.file("app/base.apk", 9000);
        dir.file("app/lib/libvelox.so", 800);

        let usage = storage_usage(places(&dir));
        assert_eq!(bytes(&usage, FfiStorageKind::App), Some(9800));
        assert_eq!(bytes(&usage, FfiStorageKind::Database), Some(4206));
        assert_eq!(bytes(&usage, FfiStorageKind::Images), Some(1500));
        assert_eq!(bytes(&usage, FfiStorageKind::FolderListings), Some(30));
        assert_eq!(bytes(&usage, FfiStorageKind::Previews), Some(200));
        assert_eq!(bytes(&usage, FfiStorageKind::Subtitles), Some(20));
        assert_eq!(bytes(&usage, FfiStorageKind::Other), Some(15));
        assert_eq!(bytes(&usage, FfiStorageKind::Documents), None);
        assert_eq!(usage.total_bytes, 9800 + 4206 + 1500 + 30 + 200 + 20 + 15);
        assert_eq!(
            usage
                .items
                .iter()
                .find(|i| i.kind == FfiStorageKind::Images)
                .unwrap()
                .files,
            2
        );
        assert_eq!(usage.database.wal_bytes, 100);
        assert_eq!(usage.database.other_bytes, 10);
        // Not a database, so the contents are unreadable, the sizes are not.
        assert!(usage.database.unreadable);
        assert_eq!(usage.database.file_bytes, 4096);
    }

    #[test]
    fn folders_outside_the_data_folder_are_walked_too() {
        // The Mac layout: each folder on its own, none inside another.
        let dir = Dir::new("separate");
        dir.file("support/velox.db", 50);
        dir.file("caches/Velox/images/p.jpg", 60);
        dir.file("caches/VeloxPlayer/previews/p.jpg", 70);
        dir.file("caches/VeloxPlayer/shaders/v/shader_1", 5);
        dir.file("docs/film.mkv", 80);
        let usage = storage_usage(FfiStoragePlaces {
            database_path: dir.path("support/velox.db"),
            core_cache_dir: dir.path("caches/Velox"),
            player_cache_dir: dir.path("caches/VeloxPlayer"),
            app_paths: vec![],
            documents_dir: Some(dir.path("docs")),
            data_dirs: vec![dir.path("support"), dir.path("missing")],
        });
        assert_eq!(bytes(&usage, FfiStorageKind::Database), Some(50));
        assert_eq!(bytes(&usage, FfiStorageKind::Images), Some(65));
        assert_eq!(bytes(&usage, FfiStorageKind::Previews), Some(70));
        assert_eq!(bytes(&usage, FfiStorageKind::Documents), Some(80));
        assert_eq!(bytes(&usage, FfiStorageKind::Other), Some(0));
        assert_eq!(usage.total_bytes, 265);
        assert_eq!(usage.items.last().unwrap().kind, FfiStorageKind::Other);
    }

    #[test]
    fn nothing_on_disk_is_all_zero() {
        let dir = Dir::new("empty");
        let usage = storage_usage(places(&dir));
        assert_eq!(usage.total_bytes, 0);
        assert!(!usage.database.unreadable);
        assert!(usage.database.tables.is_empty());
    }

    #[test]
    fn a_real_database_lists_its_tables() {
        let dir = Dir::new("tables");
        let places = places(&dir);
        fs::create_dir_all(Path::new(&places.database_path).parent().unwrap()).unwrap();
        let db = velox_storage::VeloxDatabase::open(&places.database_path).unwrap();
        let usage = storage_usage(places);
        assert!(!usage.database.unreadable);
        assert!(
            usage.database.tables.iter().any(|t| t.name == "sources"),
            "{:?}",
            usage.database.tables
        );
        assert!(bytes(&usage, FfiStorageKind::Database).unwrap() >= usage.database.file_bytes);
        drop(db);
    }
}
