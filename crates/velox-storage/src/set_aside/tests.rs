use super::*;
use crate::VeloxDatabase;
use std::sync::atomic::{AtomicU64, Ordering};

mod carry;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "velox_set_aside_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn database(&self) -> PathBuf {
        self.0.join("library.sqlite")
    }

    fn set_aside(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.contains(MARK) && !name.ends_with("-wal"))
            .filter(|name| !name.ends_with("-shm"))
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A version 1 database with a table of its own and the given fingerprint.
fn old_database(path: &Path, fingerprint: i32) -> Connection {
    let connection = Connection::open(path).unwrap();
    connection
        .execute_batch(&format!(
            "PRAGMA journal_mode = WAL;
             PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE marker (x INTEGER);
             INSERT INTO marker VALUES (7);
             PRAGMA user_version = 1;
             PRAGMA application_id = {fingerprint};"
        ))
        .unwrap();
    connection
}

fn marker(path: &Path) -> Option<i64> {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT x FROM marker", [], |row| row.get(0))
        .ok()
}

fn assert_replaced(folder: &Folder) {
    VeloxDatabase::open(folder.database()).unwrap();
    let kept = folder.set_aside();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(marker(&folder.0.join(&kept[0])), Some(7));
    assert_eq!(marker(&folder.database()), None);
    let built: i32 = Connection::open(folder.database())
        .unwrap()
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .unwrap();
    assert_eq!(built, schema::fingerprint());
}

#[test]
fn a_database_without_a_fingerprint_is_set_aside() {
    let folder = Folder::new();
    drop(old_database(&folder.database(), 0));
    assert_replaced(&folder);
}

#[test]
fn a_database_with_another_fingerprint_is_set_aside() {
    let folder = Folder::new();
    drop(old_database(
        &folder.database(),
        schema::fingerprint().wrapping_add(1),
    ));
    assert_replaced(&folder);
}

#[test]
fn rows_still_in_the_wal_are_kept() {
    let folder = Folder::new();
    let source = folder.0.join("source.sqlite");
    let open = old_database(&source, 0);
    // What a process that was killed leaves behind.
    for suffix in ["", "-wal"] {
        fs::copy(
            with_suffix(&source, suffix),
            with_suffix(&folder.database(), suffix),
        )
        .unwrap();
    }
    drop(open);
    assert!(fs::metadata(with_suffix(&folder.database(), "-wal")).is_ok_and(|wal| wal.len() > 0));
    assert_replaced(&folder);
}

#[test]
fn opening_again_keeps_the_database() {
    let folder = Folder::new();
    let first = VeloxDatabase::open(folder.database()).unwrap();
    first.set_revision_listener(None);
    // A second connection to a current database is not disturbed.
    VeloxDatabase::open(folder.database()).unwrap();
    drop(first);
    VeloxDatabase::open(folder.database()).unwrap();
    assert!(folder.set_aside().is_empty());
}

#[test]
fn a_database_in_use_is_left_alone() {
    let folder = Folder::new();
    let open = old_database(&folder.database(), 0);
    let error = VeloxDatabase::open(folder.database()).err().unwrap();
    assert!(error.to_string().contains("cannot set aside"), "{error}");
    assert!(folder.set_aside().is_empty());
    drop(open);
    assert_eq!(marker(&folder.database()), Some(7));
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new();
    drop(old_database(&folder.database(), 0));
    let mode = |mode| fs::set_permissions(&folder.0, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    // Permissions do not stop an administrator account.
    let protected = fs::write(folder.0.join("probe"), b"").is_err();
    let result = VeloxDatabase::open(folder.database());
    mode(0o700);
    if protected {
        assert!(result.is_err());
        assert!(folder.set_aside().is_empty());
        assert_eq!(marker(&folder.database()), Some(7));
    }
}

#[test]
fn only_the_two_newest_old_databases_are_kept() {
    let folder = Folder::new();
    let name = |rest: &str| format!("library.sqlite{MARK}{rest}");
    let oldest = name("20200101-000000.000");
    let older = name("20210101-000000.000");
    let users = [name("mine"), "library.sqlite.backup".to_string()];
    for file in [&oldest, &older, &users[0], &users[1]] {
        fs::write(folder.0.join(file), b"old").unwrap();
    }
    drop(old_database(&folder.database(), 0));
    VeloxDatabase::open(folder.database()).unwrap();
    let kept = folder.set_aside();
    assert!(!kept.contains(&oldest), "{kept:?}");
    assert!(kept.contains(&older), "{kept:?}");
    assert_eq!(kept.len(), 3, "two of ours and the user's: {kept:?}");
    for file in &users {
        assert!(folder.0.join(file).exists(), "{file}");
    }
}

#[test]
fn a_released_app_never_replaces_a_database() {
    let folder = Folder::new();
    drop(old_database(&folder.database(), 0));
    set_aside_if_stale(&folder.database(), false).unwrap();
    assert!(folder.set_aside().is_empty());
    assert_eq!(marker(&folder.database()), Some(7));
}

/// A second schema version means databases are being upgraded, which only a
/// released app does; replacing them must be off by then.
#[test]
fn replacing_databases_ends_with_version_one() {
    let replaces = schema::UNRELEASED;
    assert!(!replaces || schema::CURRENT_SCHEMA_VERSION == 1);
}

#[test]
fn a_newer_database_is_refused_and_left_alone() {
    let folder = Folder::new();
    let connection = old_database(&folder.database(), 0);
    connection
        .execute_batch("PRAGMA user_version = 99")
        .unwrap();
    drop(connection);
    assert!(matches!(
        VeloxDatabase::open(folder.database()),
        Err(StorageError::UnsupportedSchemaVersion { found: 99, .. })
    ));
    assert!(folder.set_aside().is_empty());
}
