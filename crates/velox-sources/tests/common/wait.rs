use std::time::{Duration, Instant};

use velox_sources::FakeClock;

/// Real-time cap for waiting on something that is expected to happen.
pub const WAIT: Duration = Duration::from_secs(30);

/// Waits until `cond` holds, however slow the machine is.
pub async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    let mut spins = 0u32;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        spins = spins.wrapping_add(1);
        if spins % 50 == 0 {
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
