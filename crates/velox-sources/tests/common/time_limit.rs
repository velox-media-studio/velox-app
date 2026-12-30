use std::io::Write;
use std::sync::mpsc;
use std::time::Duration;

/// Default real-time cap for one async test. `VELOX_TEST_LIMIT_SECS` raises it
/// on slow machines.
const DEFAULT_LIMIT_SECS: u64 = 60;

pub(super) fn limit() -> Duration {
    let secs = std::env::var("VELOX_TEST_LIMIT_SECS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_LIMIT_SECS);
    Duration::from_secs(secs)
}

/// Disarms the watchdog when the test ends.
#[must_use]
pub struct TimeLimit(#[allow(dead_code)] mpsc::Sender<()>);

/// Fails the whole test binary, naming the test, if the guard is still alive
/// after the limit. A separate thread is used so that a test blocked
/// synchronously is caught too.
pub fn time_limit() -> TimeLimit {
    let name = std::thread::current()
        .name()
        .unwrap_or("unknown test")
        .to_string();
    let limit = limit();
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if rx.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
            // Written directly: the harness captures `eprintln!`.
            let _ = writeln!(
                std::io::stderr(),
                "\ntest {name} exceeded {limit:?} of real time, aborting"
            );
            std::process::exit(101);
        }
    });
    TimeLimit(tx)
}
