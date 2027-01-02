//! How much room the database takes, for the storage settings page.
//!
//! Reads through a connection of its own, so it needs no open library and never
//! waits for the writer: in WAL mode a reader sees the last committed state.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::StorageError;

/// The files of one database and what fills the main one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DatabaseUsage {
    /// The main file.
    pub file_bytes: u64,
    /// The write-ahead log, written back into the main file now and then.
    pub wal_bytes: u64,
    /// The shared-memory index and a rollback journal, where there are.
    pub other_bytes: u64,
    /// Pages of the main file that hold nothing and are reused first.
    pub free_bytes: u64,
    /// Each table with its indexes, largest first. Empty when the file could
    /// not be read.
    pub tables: Vec<TableUsage>,
}

impl DatabaseUsage {
    /// Every file together.
    pub fn total_bytes(&self) -> u64 {
        self.file_bytes + self.wal_bytes + self.other_bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableUsage {
    pub name: String,
    /// The table and its indexes.
    pub bytes: u64,
}

/// The files that belong to the database at `path`, the main file first.
pub fn database_files(path: &Path) -> [std::path::PathBuf; 4] {
    let with = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        std::path::PathBuf::from(name)
    };
    [
        path.to_path_buf(),
        with("-wal"),
        with("-shm"),
        with("-journal"),
    ]
}

/// Sizes of the database at `path`. A missing file is empty and is not
/// created. The file sizes are always filled in; an error means the contents
/// could not be read.
pub fn database_usage(path: &Path) -> (DatabaseUsage, Result<(), StorageError>) {
    let [main, wal, shm, journal] = database_files(path);
    let size = |file: &Path| std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    let mut usage = DatabaseUsage {
        file_bytes: size(&main),
        wal_bytes: size(&wal),
        other_bytes: size(&shm) + size(&journal),
        ..DatabaseUsage::default()
    };
    if !main.is_file() {
        return (usage, Ok(()));
    }
    let result = read_contents(&main).map(|(free, tables)| {
        usage.free_bytes = free;
        usage.tables = tables;
    });
    (usage, result)
}

fn read_contents(path: &Path) -> Result<(u64, Vec<TableUsage>), StorageError> {
    // Read-only, so that closing it never checkpoints or removes the log, even
    // when it is the last connection or the main file is damaged.
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(2))?;
    let page_size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    let free_pages: i64 = conn.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
    let mut stmt = conn.prepare(
        "SELECT COALESCE(m.tbl_name, d.name) AS owner, SUM(d.pgsize) AS bytes
         FROM (SELECT name, pgsize FROM dbstat WHERE aggregate = TRUE) AS d
         LEFT JOIN sqlite_schema AS m ON m.name = d.name
         GROUP BY owner
         ORDER BY bytes DESC, owner",
    )?;
    let tables = stmt
        .query_map([], |row| {
            Ok(TableUsage {
                name: row.get(0)?,
                bytes: row.get::<_, i64>(1)?.max(0) as u64,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(((free_pages.max(0) * page_size.max(0)) as u64, tables))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VeloxDatabase;
    use velox_test_support::ScratchDir;

    #[test]
    fn a_missing_database_is_empty_and_not_created() {
        let dir = ScratchDir::new(
            std::env::temp_dir(),
            &format!("velox-usage-missing-{}", std::process::id()),
        );
        let path = dir.db();
        let (usage, result) = database_usage(&path);
        assert!(result.is_ok());
        assert_eq!(usage, DatabaseUsage::default());
        assert!(!path.exists());
    }

    #[test]
    fn an_open_library_is_measured_by_table() {
        let dir = ScratchDir::new(
            std::env::temp_dir(),
            &format!("velox-usage-open-{}", std::process::id()),
        );
        let path = dir.db();
        let db = VeloxDatabase::open(&path).unwrap();
        let (usage, result) = database_usage(&path);
        result.unwrap();
        assert!(usage.file_bytes > 0);
        assert!(!usage.tables.is_empty());
        // Indexes count toward their table, so no index name is listed.
        let conn = Connection::open(&path).unwrap();
        let indexes: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'index'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(!indexes.is_empty());
        assert!(usage.tables.iter().all(|t| !indexes.contains(&t.name)));
        let listed: u64 = usage.tables.iter().map(|t| t.bytes).sum();
        assert!(listed <= usage.file_bytes + usage.wal_bytes);
        assert!(usage.tables.windows(2).all(|w| w[0].bytes >= w[1].bytes));
        drop(db);
    }

    #[test]
    fn a_closed_library_is_read_and_left_as_it_was() {
        let dir = ScratchDir::new(
            std::env::temp_dir(),
            &format!("velox-usage-closed-{}", std::process::id()),
        );
        let path = dir.db();
        drop(VeloxDatabase::open(&path).unwrap());
        let [main, wal, ..] = database_files(&path);
        let before = std::fs::read(&main).unwrap();
        let (usage, result) = database_usage(&path);
        result.unwrap();
        assert!(!usage.tables.is_empty());
        assert_eq!(std::fs::read(&main).unwrap(), before);
        // SQLite may leave an empty log behind, which means no log.
        assert_eq!(std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0), 0);
    }

    #[test]
    fn a_damaged_file_keeps_its_log() {
        let dir = ScratchDir::new(
            std::env::temp_dir(),
            &format!("velox-usage-damaged-{}", std::process::id()),
        );
        let path = dir.db();
        let [main, wal, ..] = database_files(&path);
        std::fs::write(&main, vec![0u8; 4096]).unwrap();
        std::fs::write(&wal, vec![1u8; 100]).unwrap();
        let (usage, _) = database_usage(&path);
        assert_eq!(usage.wal_bytes, 100);
        assert_eq!(std::fs::read(&wal).unwrap(), vec![1u8; 100]);
    }

    #[test]
    fn freed_pages_are_counted() {
        let dir = ScratchDir::new(
            std::env::temp_dir(),
            &format!("velox-usage-free-{}", std::process::id()),
        );
        let path = dir.db();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE big(data BLOB);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200)
             INSERT INTO big SELECT zeroblob(4096) FROM n;
             DELETE FROM big;",
        )
        .unwrap();
        let (usage, result) = database_usage(&path);
        result.unwrap();
        assert!(usage.free_bytes >= 200 * 4096, "{usage:?}");
    }
}
