//! The write-ahead log stays small while readers never all let go.

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use velox_test_support::ScratchDir;

/// One megabyte a commit, so 400 MB of log if it is never restarted.
const COMMITS: usize = 400;

#[test]
fn the_log_stays_small_while_readers_take_turns() {
    // Small enough for the system's temporary directory, and named by process so
    // that two checkouts can run it at once.
    let dir = ScratchDir::new(
        std::env::temp_dir(),
        &format!("velox_wal_{}", std::process::id()),
    );
    let path = dir.db();
    let db = VeloxDatabase::open(&path).expect("open");
    db.write_conn()
        .expect("write")
        .execute_batch("CREATE TABLE scratch (id INTEGER PRIMARY KEY, data BLOB)")
        .expect("table");
    let wal = path.with_extension("sqlite-wal");

    let stop = AtomicBool::new(false);
    let largest = std::thread::scope(|scope| {
        // Two readers, half a turn apart: one always holds a snapshot.
        for (index, reader) in db.read.iter().enumerate() {
            let stop = &stop;
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(20 * index as u64));
                while !stop.load(Ordering::Relaxed) {
                    let conn = reader.lock().expect("read");
                    conn.execute_batch("BEGIN").expect("begin");
                    conn.query_row("SELECT COUNT(*) FROM scratch", [], |_| Ok(()))
                        .expect("count");
                    std::thread::sleep(Duration::from_millis(40));
                    conn.execute_batch("COMMIT").expect("commit");
                }
            });
        }
        let mut largest = 0;
        for commit in 0..COMMITS {
            db.write_conn()
                .expect("write")
                .execute(
                    "INSERT OR REPLACE INTO scratch VALUES (?1, randomblob(1048576))",
                    [(commit % 8) as i64],
                )
                .expect("insert");
            largest = largest.max(std::fs::metadata(&wal).map_or(0, |wal| wal.len()));
            std::thread::sleep(Duration::from_millis(5));
        }
        stop.store(true, Ordering::Relaxed);
        largest
    });
    drop(db);
    println!("largest log: {} MB", largest >> 20);
    assert!(largest < 160 << 20, "the log reached {} MB", largest >> 20);
}
