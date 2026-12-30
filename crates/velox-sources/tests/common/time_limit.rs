use std::io::Write;
use std::sync::mpsc;
use std::time::Duration;

/// Real-time cap for one async test.
const LIMIT: Duration = Duration::from_secs(60);

/// Disarms the watchdog when the test ends.
#[must_use]
pub struct TimeLimit(#[allow(dead_code)] mpsc::Sender<()>);

/// Fails the whole test binary, naming the test, if the guard is still alive
/// after [`LIMIT`]. A separate thread is used so that a test blocked
/// synchronously is caught too.
pub fn time_limit() -> TimeLimit {
    let name = std::thread::current()
        .name()
        .unwrap_or("unknown test")
        .to_string();
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if rx.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
            // Written directly: the harness captures `eprintln!`.
            let _ = writeln!(
                std::io::stderr(),
                "\ntest {name} exceeded {LIMIT:?} of real time, aborting"
            );
            std::process::exit(101);
        }
    });
    TimeLimit(tx)
}
