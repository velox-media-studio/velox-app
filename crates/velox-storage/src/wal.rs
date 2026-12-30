//! Keeps the write-ahead log from growing without bound.
//!
//! SQLite restarts the log only when no reader still needs it. Readers that
//! take turns, such as searches during a scan, can keep one busy for good, so
//! the writer now and then waits a moment for them and truncates it.

use rusqlite::Connection;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The log size that is worth a truncating checkpoint.
pub(crate) const LIMIT_BYTES: u64 = 64 * 1024 * 1024;
/// How long the writer waits for readers to move on.
const WAIT: Duration = Duration::from_millis(200);
/// The shortest time between two attempts.
const EVERY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct WalLimit {
    last_attempt: Mutex<Option<Instant>>,
}

impl WalLimit {
    /// Truncates the log of `write` if it is over [`LIMIT_BYTES`]. Gives up,
    /// to try again later, when readers do not let go in time.
    pub(crate) fn apply(&self, write: &Connection, busy_timeout: Duration) {
        let Some(path) = write.path().filter(|path| !path.is_empty()) else {
            return;
        };
        let too_large =
            std::fs::metadata(format!("{path}-wal")).is_ok_and(|wal| wal.len() > LIMIT_BYTES);
        if !too_large || !write.is_autocommit() {
            return;
        }
        {
            let Ok(mut last) = self.last_attempt.lock() else {
                return;
            };
            if last.is_some_and(|at| at.elapsed() < EVERY) {
                return;
            }
            *last = Some(Instant::now());
        }
        let result = write
            .busy_timeout(WAIT)
            .and_then(|()| write.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())));
        if let Err(error) = result {
            tracing::debug!(%error, "the write-ahead log was not truncated");
        }
        if let Err(error) = write.busy_timeout(busy_timeout) {
            tracing::warn!(%error, "the busy timeout was not restored");
        }
    }
}
