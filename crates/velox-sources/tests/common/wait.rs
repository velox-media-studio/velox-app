use std::time::{Duration, Instant};

use velox_sources::{FakeClock, FolderCursor, FolderSnapshot};

/// Real-time cap for waiting on something that is expected to happen.
pub const WAIT: Duration = Duration::from_secs(30);

/// Waits until `cond` holds, however slow the machine is.
pub async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    // A raised test limit means a slow machine, so allow more here too.
    let deadline = Instant::now() + WAIT.max(super::time_limit::limit() / 2);
    let mut spins = 0u32;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        spins = spins.wrapping_add(1);
        if spins.is_multiple_of(50) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        } else {
            tokio::task::yield_now().await;
        }
    }
}

/// Waits until `count` tasks sleep on the fake clock until `delay` from now.
pub async fn sleeping_n(clock: &FakeClock, delay: Duration, count: usize) {
    wait_until(&format!("{count} task(s) sleeping for {delay:?}"), || {
        clock.sleepers_in(delay) >= count
    })
    .await;
}

pub async fn sleeping(clock: &FakeClock, delay: Duration) {
    sleeping_n(clock, delay, 1).await;
}

/// Waits until no task is waiting for the fake clock.
pub async fn nothing_sleeping(clock: &FakeClock) {
    wait_until("no task sleeping on the fake clock", || {
        clock.pending_sleepers() == 0
    })
    .await;
}

/// Gives background tasks a chance to run before asserting that something did
/// NOT happen. There is no event to wait for in that case; a slow machine can
/// only make such an assertion weaker, never make it fail.
pub async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
}

/// Returns the first stale (cached) snapshot. If the cache has not been read
/// when the 300 ms mark passes, an empty incomplete snapshot comes first; which
/// of the two happens depends on the machine. Anything else fails.
pub async fn next_stale(cursor: &mut FolderCursor) -> FolderSnapshot {
    loop {
        let snapshot = tokio::time::timeout(WAIT, cursor.next())
            .await
            .expect("stale snapshot not delivered")
            .expect("cursor ended before the stale snapshot")
            .expect("listing failed before the stale snapshot");
        if snapshot.stale {
            return snapshot;
        }
        assert!(
            !snapshot.complete && snapshot.entries.is_empty(),
            "only an empty placeholder may precede the stale snapshot"
        );
    }
}
