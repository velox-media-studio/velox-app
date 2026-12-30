use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;
use velox_protocol::source::BoxFuture;

/// Injectable clock used for retries, timeouts, cache aging and timestamps.
pub trait Clock: Send + Sync {
    fn now_epoch_sec(&self) -> i64;
    /// Monotonic time since an arbitrary origin.
    fn now_monotonic(&self) -> Duration;
    /// Sleeps until the given monotonic instant.
    fn sleep_until(&self, target: Duration) -> BoxFuture<'static, ()>;

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        let target = self.now_monotonic().saturating_add(duration);
        self.sleep_until(target)
    }
}

/// Real wall-clock and Tokio timer implementation.
pub struct RealClock {
    origin: Instant,
}

impl RealClock {
    pub fn boxed() -> Arc<dyn Clock> {
        Arc::new(Self {
            origin: Instant::now(),
        })
    }
}

impl Default for RealClock {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Clock for RealClock {
    fn now_epoch_sec(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn now_monotonic(&self) -> Duration {
        self.origin.elapsed()
    }

    fn sleep_until(&self, target: Duration) -> BoxFuture<'static, ()> {
        let now = self.now_monotonic();
        let wait = target.saturating_sub(now);
        Box::pin(async move {
            tokio::time::sleep(wait).await;
        })
    }
}

struct FakeInner {
    now: Duration,
    epoch_base: i64,
    version: u64,
    /// Wake-up times of the sleep futures that are currently alive.
    sleepers: HashMap<u64, Duration>,
    next_sleeper: u64,
}

/// Removes a sleeper from the register when its future completes or is dropped.
struct Sleeper {
    inner: Arc<Mutex<FakeInner>>,
    id: u64,
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.sleepers.remove(&self.id);
    }
}

/// Deterministic clock for tests. Sleeping tasks wake only when advanced.
#[derive(Clone)]
pub struct FakeClock {
    inner: Arc<Mutex<FakeInner>>,
    tx: Arc<watch::Sender<u64>>,
}

impl FakeClock {
    pub fn new(epoch_sec: i64) -> Self {
        let (tx, _rx) = watch::channel(0u64);
        Self {
            inner: Arc::new(Mutex::new(FakeInner {
                now: Duration::ZERO,
                epoch_base: epoch_sec,
                version: 0,
                sleepers: HashMap::new(),
                next_sleeper: 0,
            })),
            tx: Arc::new(tx),
        }
    }

    pub fn advance(&self, duration: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.now = inner.now.saturating_add(duration);
        inner.version = inner.version.wrapping_add(1);
        let version = inner.version;
        drop(inner);
        let _ = self.tx.send(version);
    }

    pub fn advance_secs(&self, secs: u64) {
        self.advance(Duration::from_secs(secs));
    }

    /// Number of live sleeps that end exactly `delay` from now. A test waits
    /// for this before advancing, so the sleeper cannot be created too late.
    pub fn sleepers_in(&self, delay: Duration) -> usize {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let target = inner.now.saturating_add(delay);
        inner.sleepers.values().filter(|&&t| t == target).count()
    }

    /// Number of live sleeps that have not reached their wake-up time.
    pub fn pending_sleepers(&self) -> usize {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.sleepers.values().filter(|&&t| t > inner.now).count()
    }
}

impl Clock for FakeClock {
    fn now_epoch_sec(&self) -> i64 {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.epoch_base + inner.now.as_secs() as i64
    }

    fn now_monotonic(&self) -> Duration {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).now
    }

    fn sleep_until(&self, target: Duration) -> BoxFuture<'static, ()> {
        let inner = Arc::clone(&self.inner);
        let mut rx = self.tx.subscribe();
        let id = {
            let mut state = inner.lock().unwrap_or_else(|p| p.into_inner());
            let id = state.next_sleeper;
            state.next_sleeper = id.wrapping_add(1);
            state.sleepers.insert(id, target);
            id
        };
        let sleeper = Sleeper {
            inner: Arc::clone(&inner),
            id,
        };
        Box::pin(async move {
            let _sleeper = sleeper;
            loop {
                {
                    let state = inner.lock().unwrap_or_else(|p| p.into_inner());
                    if state.now >= target {
                        return;
                    }
                }
                if rx.changed().await.is_err() {
                    return;
                }
            }
        })
    }
}
