use crate::error::{ErrorCategory, ProtocolError};
use crate::link::{Demand, LinkReport};
use crate::lock;
use crate::source::{BoxFuture, MediaSource};
use bytes::Bytes;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{watch, Notify, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const MIN_REQUEST_BYTES: usize = 64 * 1024;
const RECOVERY_SUCCESSES: u32 = 2;
const PASSTHROUGH_HEALTH_KEY: u64 = u64::MAX;
/// Reads that someone is waiting for may run beside a full window.
const FOREGROUND_READS: usize = 4;
/// Positions read in turn, such as the separate audio and video of one file.
const TRACKED_RUNS: usize = 4;
/// The window holds about this much of what the source has been delivering.
const WINDOW_SPAN: Duration = Duration::from_secs(1);
const SPEED_SPAN: Duration = Duration::from_secs(2);
/// How much time spent reading the reported speed looks back on.
const BUSY_SPAN: Duration = Duration::from_secs(4);
/// Least of it before there is a speed to report.
const BUSY_LEAST: Duration = Duration::from_millis(300);
/// Chunks the window holds at least for each of several connections.
const CHUNKS_PER_LANE: u64 = 3;
/// A single read may wait this many silence limits while other reads deliver.
const CEILING_FACTOR: u32 = 4;

/// Settings for [`ReadAheadBuffer`].
#[derive(Debug, Clone, Copy)]
pub struct ReadAheadConfig {
    /// Fixed chunk size in bytes (default: 256 KiB). One chunk is one request.
    pub chunk_size: usize,
    /// Retained for source compatibility; cache capacity is governed by
    /// `max_cached_bytes`.
    pub max_cached_chunks: usize,
    /// Most chunks to read ahead of a sequential reader (default: 16). The
    /// window starts empty after a seek and grows with the sequential run and
    /// the measured speed of the source.
    pub prefetch_chunks: usize,
    /// Maximum bytes kept in the chunk cache (default: 16 MiB).
    pub max_cached_bytes: usize,
    /// Maximum concurrent background prefetch downloads (default: 16).
    pub max_prefetch_concurrency: usize,
    /// Enables caching and background read-ahead. Set to `false` for a direct
    /// passthrough (`ReadAheadConfig::passthrough()`).
    pub prefetch_enabled: bool,
    /// Total time budget for retrying transient errors before failing
    /// (default: 45 seconds).
    pub retry_timeout: Duration,
    /// How long the source may deliver nothing before a waiting read counts as
    /// a timed-out transient failure (default: 15 seconds). A slow source that
    /// keeps delivering is waited for.
    pub read_timeout: Duration,
}

impl Default for ReadAheadConfig {
    fn default() -> Self {
        Self {
            chunk_size: 256 * 1024,
            max_cached_chunks: 64,
            prefetch_chunks: 16,
            max_cached_bytes: 16 * 1024 * 1024,
            max_prefetch_concurrency: 16,
            prefetch_enabled: true,
            retry_timeout: Duration::from_secs(45),
            read_timeout: Duration::from_secs(15),
        }
    }
}

impl ReadAheadConfig {
    /// Returns a passthrough configuration with no cache and no background
    /// read-ahead, suitable for local files served from a persistent handle.
    pub const fn passthrough() -> Self {
        Self {
            chunk_size: 1024 * 1024,
            max_cached_chunks: 0,
            prefetch_chunks: 0,
            max_cached_bytes: 0,
            max_prefetch_concurrency: 0,
            prefetch_enabled: false,
            retry_timeout: Duration::from_secs(45),
            read_timeout: Duration::from_secs(15),
        }
    }
}

/// Subscribable health state of a media source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceHealth {
    /// The source is operating normally.
    Healthy,
    /// Transient errors are being retried.
    Reconnecting {
        /// When the current reconnect sequence started.
        since: Instant,
        /// Attempts made in the current reconnect sequence.
        attempts: u32,
    },
    /// A request failed terminally or exhausted its retry budget.
    Failed {
        /// Broad category of the failure.
        category: ErrorCategory,
        /// Human-readable failure text.
        message: String,
    },
}

/// What a buffer has asked of its source so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadStats {
    /// Bytes the source has delivered.
    pub bytes_read: u64,
    /// Reads sent to the source.
    pub requests: u64,
    /// Reads given up on because the source was silent.
    pub timeouts: u64,
    /// Bytes delivered and then dropped without ever being handed out.
    pub wasted_bytes: u64,
    /// Longest single read since the previous call to
    /// [`ReadAheadBuffer::stats`], in milliseconds.
    pub slowest_ms: u64,
    /// Times the source had to reconnect.
    pub reconnects: u64,
    /// Time spent reconnecting, in milliseconds.
    pub reconnect_ms: u64,
    /// Bytes per second while reads were outstanding, lately; zero while
    /// unknown.
    pub speed: u64,
    /// The connections of a source that can use several; zeros otherwise.
    pub link: LinkReport,
}

impl ReadStats {
    /// Sums two, keeping the longer slowest read.
    pub(crate) fn add(&mut self, other: ReadStats) {
        self.bytes_read += other.bytes_read;
        self.requests += other.requests;
        self.timeouts += other.timeouts;
        self.wasted_bytes += other.wasted_bytes;
        self.slowest_ms = self.slowest_ms.max(other.slowest_ms);
        self.reconnects += other.reconnects;
        self.reconnect_ms += other.reconnect_ms;
        // A video and what is read beside it share the link.
        self.speed = self.speed.max(other.speed);
        if (other.link.lanes, other.link.rtt_ms) > (self.link.lanes, self.link.rtt_ms) {
            self.link = other.link;
        }
    }
}

#[derive(Default)]
struct Counters {
    bytes_read: AtomicU64,
    requests: AtomicU64,
    timeouts: AtomicU64,
    wasted_bytes: AtomicU64,
    slowest_ms: AtomicU64,
}

/// Recent deliveries, for the speed of the source and for how long it has been
/// silent.
struct Meter {
    since: Instant,
    last: Instant,
    done: VecDeque<(Instant, usize)>,
    /// Reads outstanding, and a clock that only runs while there are any: a
    /// reader that has enough does not make the source look slow.
    outstanding: usize,
    busy: Duration,
    busy_from: Instant,
    /// Deliveries by that clock.
    busy_done: VecDeque<(Duration, usize)>,
    rate: u64,
}

impl Meter {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            since: now,
            last: now,
            done: VecDeque::new(),
            outstanding: 0,
            busy: Duration::ZERO,
            busy_from: now,
            busy_done: VecDeque::new(),
            rate: 0,
        }
    }

    fn busy_now(&self, now: Instant) -> Duration {
        match self.outstanding {
            0 => self.busy,
            _ => self.busy + now.duration_since(self.busy_from),
        }
    }

    fn started_reading(&mut self) {
        let now = Instant::now();
        if self.outstanding == 0 {
            self.busy_from = now;
        }
        self.outstanding += 1;
        self.forget(now);
        if self.done.is_empty() {
            self.since = now;
        }
    }

    /// Every read that started ends here, whatever became of it.
    fn stopped_reading(&mut self) {
        let now = Instant::now();
        self.busy = self.busy_now(now);
        self.busy_from = now;
        self.outstanding = self.outstanding.saturating_sub(1);
    }

    /// Bytes per second of reading lately, zero while unknown.
    fn rate(&self) -> u64 {
        self.rate
    }

    fn delivered(&mut self, bytes: usize) {
        let now = Instant::now();
        self.last = now;
        self.done.push_back((now, bytes));
        self.forget(now);
        let busy = self.busy_now(now);
        self.busy_done.push_back((busy, bytes));
        let from = busy.saturating_sub(BUSY_SPAN);
        while self.busy_done.front().is_some_and(|(at, _)| *at < from) {
            self.busy_done.pop_front();
        }
        let span = busy.min(BUSY_SPAN);
        if span >= BUSY_LEAST {
            let bytes: usize = self.busy_done.iter().map(|(_, bytes)| bytes).sum();
            self.rate = (bytes as f64 / span.as_secs_f64()) as u64;
        }
    }

    fn forget(&mut self, now: Instant) {
        while self
            .done
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > SPEED_SPAN)
        {
            self.done.pop_front();
        }
    }

    /// Bytes per second lately, unknown until something arrived.
    fn speed(&mut self) -> Option<f64> {
        let now = Instant::now();
        self.forget(now);
        if self.done.is_empty() {
            return None;
        }
        let bytes: usize = self.done.iter().map(|(_, bytes)| bytes).sum();
        let span = now
            .duration_since(self.since)
            .clamp(Duration::from_millis(100), SPEED_SPAN);
        Some(bytes as f64 / span.as_secs_f64())
    }
}

/// A sequential reader: where it last was and how many chunks it has moved on.
struct Run {
    at: u64,
    length: u32,
}

struct RetryRecord {
    since: Instant,
    attempts: u32,
}

struct HealthTracker {
    tx: watch::Sender<SourceHealth>,
    active: Mutex<HashMap<u64, RetryRecord>>,
    /// The last terminal failure, until a read succeeds again. Only locked
    /// while `active` is held or on its own.
    failure: Mutex<Option<SourceHealth>>,
}

impl HealthTracker {
    fn new() -> Arc<Self> {
        let (tx, _rx) = watch::channel(SourceHealth::Healthy);
        Arc::new(Self {
            tx,
            active: Mutex::new(HashMap::new()),
            failure: Mutex::new(None),
        })
    }

    fn current(&self) -> SourceHealth {
        self.tx.borrow().clone()
    }

    fn subscribe(&self) -> watch::Receiver<SourceHealth> {
        self.tx.subscribe()
    }

    fn publish(&self, next: SourceHealth) {
        let changed = *self.tx.borrow() != next;
        if changed {
            self.tx.send_replace(next);
        }
    }

    /// Wakes subscribers even when the health value did not change.
    fn reannounce(&self) {
        let current = self.tx.borrow().clone();
        self.tx.send_replace(current);
    }

    fn publish_reconnecting(&self, active: &HashMap<u64, RetryRecord>) {
        let mut since: Option<Instant> = None;
        let mut attempts = 0u32;
        for record in active.values() {
            since = Some(match since {
                Some(existing) if existing <= record.since => existing,
                _ => record.since,
            });
            if record.attempts > attempts {
                attempts = record.attempts;
            }
        }
        if let Some(since) = since {
            self.publish(SourceHealth::Reconnecting { since, attempts });
        }
    }

    fn mark_reconnecting(&self, idx: u64, since: Instant, attempts: u32) {
        let mut active = lock(&self.active);
        let entry = active.entry(idx).or_insert(RetryRecord { since, attempts });
        if since < entry.since {
            entry.since = since;
        }
        if attempts > entry.attempts {
            entry.attempts = attempts;
        }
        self.publish_reconnecting(&active);
    }

    fn mark_success(&self, idx: u64) {
        let mut active = lock(&self.active);
        active.remove(&idx);
        *lock(&self.failure) = None;
        if active.is_empty() {
            self.publish(SourceHealth::Healthy);
        } else {
            self.publish_reconnecting(&active);
        }
    }

    fn mark_failed(&self, idx: u64, err: &ProtocolError) {
        let mut active = lock(&self.active);
        active.remove(&idx);
        let failed = SourceHealth::Failed {
            category: err.category(),
            message: err.to_string(),
        };
        *lock(&self.failure) = Some(failed.clone());
        self.publish(failed);
    }

    fn mark_cancelled(&self, idx: u64) {
        let mut active = lock(&self.active);
        active.remove(&idx);
        if active.is_empty() {
            if matches!(*self.tx.borrow(), SourceHealth::Reconnecting { .. }) {
                // Giving up on an attempt says nothing about the source, so
                // an earlier failure still stands.
                let failed = lock(&self.failure).clone();
                self.publish(failed.unwrap_or(SourceHealth::Healthy));
            }
        } else {
            self.publish_reconnecting(&active);
        }
    }
}

struct CacheEntry {
    data: Bytes,
    last_used: u64,
    handed_out: bool,
}

struct CacheState {
    entries: HashMap<u64, CacheEntry>,
    total_bytes: usize,
    max_bytes: usize,
    tick: u64,
}

impl CacheState {
    fn new(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            max_bytes,
            tick: 0,
        }
    }

    fn get(&mut self, idx: u64) -> Option<Bytes> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        if let Some(entry) = self.entries.get_mut(&idx) {
            entry.last_used = tick;
            entry.handed_out = true;
            Some(entry.data.clone())
        } else {
            None
        }
    }

    /// Returns the bytes that left the cache, or never entered it, unused.
    fn insert(&mut self, idx: u64, data: Bytes, handed_out: bool) -> usize {
        let unused = if handed_out { 0 } else { data.len() };
        if self.max_bytes == 0 || data.len() > self.max_bytes {
            return unused;
        }
        if self.entries.contains_key(&idx) {
            return unused;
        }
        let mut wasted = 0;
        while self.total_bytes + data.len() > self.max_bytes {
            let mut victim: Option<(u64, u64)> = None;
            for (key, entry) in &self.entries {
                match victim {
                    Some((_, best_tick)) if best_tick <= entry.last_used => {}
                    _ => victim = Some((*key, entry.last_used)),
                }
            }
            match victim {
                Some((key, _)) => {
                    if let Some(removed) = self.entries.remove(&key) {
                        self.total_bytes = self.total_bytes.saturating_sub(removed.data.len());
                        if !removed.handed_out {
                            wasted += removed.data.len();
                        }
                    }
                }
                None => return wasted + unused,
            }
        }
        self.tick = self.tick.wrapping_add(1);
        let len = data.len();
        self.entries.insert(
            idx,
            CacheEntry {
                data,
                last_used: self.tick,
                handed_out,
            },
        );
        self.total_bytes += len;
        wasted
    }

    fn contains(&self, idx: u64) -> bool {
        self.entries.contains_key(&idx)
    }

    fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

struct AdaptiveRequest {
    limit: usize,
    consecutive_successes: u32,
}

impl AdaptiveRequest {
    fn new(chunk_size: usize) -> Self {
        Self {
            limit: chunk_size.max(1),
            consecutive_successes: 0,
        }
    }

    fn current_limit(&self) -> usize {
        self.limit.max(1)
    }

    fn on_timeout(&mut self, chunk_size: usize) {
        self.limit = chunk_size.clamp(1, MIN_REQUEST_BYTES);
        self.consecutive_successes = 0;
    }

    fn on_success(&mut self, chunk_size: usize) {
        let chunk_size = chunk_size.max(1);
        if self.limit >= chunk_size {
            self.limit = chunk_size;
            self.consecutive_successes = 0;
            return;
        }
        self.consecutive_successes = self.consecutive_successes.saturating_add(1);
        if self.consecutive_successes >= RECOVERY_SUCCESSES {
            self.limit = self.limit.saturating_mul(2).min(chunk_size).max(1);
            self.consecutive_successes = 0;
        }
    }
}

struct Flight {
    idx: u64,
    state: watch::Sender<Option<Arc<FlightOutcome>>>,
    cancel: CancellationToken,
    waiters: AtomicUsize,
    foreground_waiters: AtomicUsize,
    background: bool,
    finished: AtomicBool,
    priority: AtomicBool,
    priority_notify: Notify,
    /// A request for it is with the source. It is then left to finish: the
    /// source sends the data whether or not anyone still wants it.
    in_air: AtomicBool,
}

impl Flight {
    fn new(idx: u64, cancel: CancellationToken, background: bool) -> Self {
        let (state, _rx) = watch::channel(None);
        Self {
            idx,
            state,
            cancel,
            waiters: AtomicUsize::new(0),
            foreground_waiters: AtomicUsize::new(0),
            background,
            finished: AtomicBool::new(false),
            priority: AtomicBool::new(false),
            priority_notify: Notify::new(),
            in_air: AtomicBool::new(false),
        }
    }

    /// Nobody is waiting for it and it was not read ahead for anyone.
    fn orphaned(&self) -> bool {
        !self.background && self.waiters.load(Ordering::SeqCst) == 0
    }
}

enum FlightOutcome {
    Ready(Bytes),
    Failed(Arc<ProtocolError>),
    Cancelled,
}

enum AttemptOutcome {
    Read(Result<Bytes, ProtocolError>),
    TimedOut,
    RetryNow,
    Cancelled,
}

struct WaiterGuard<'a> {
    flights: &'a Mutex<HashMap<u64, Arc<Flight>>>,
    flight: Arc<Flight>,
    foreground: bool,
}

impl<'a> WaiterGuard<'a> {
    fn new(
        flights: &'a Mutex<HashMap<u64, Arc<Flight>>>,
        flight: Arc<Flight>,
        foreground: bool,
    ) -> WaiterGuard<'a> {
        flight.waiters.fetch_add(1, Ordering::SeqCst);
        if foreground {
            flight.foreground_waiters.fetch_add(1, Ordering::SeqCst);
        }
        WaiterGuard {
            flights,
            flight,
            foreground,
        }
    }
}

impl Drop for WaiterGuard<'_> {
    fn drop(&mut self) {
        self.flight.waiters.fetch_sub(1, Ordering::SeqCst);
        if self.foreground {
            self.flight
                .foreground_waiters
                .fetch_sub(1, Ordering::SeqCst);
        }
        let should_cancel = self.flight.orphaned()
            && !self.flight.in_air.load(Ordering::SeqCst)
            && !self.flight.finished.load(Ordering::SeqCst);
        if should_cancel {
            self.flight.cancel.cancel();
            let mut map = lock(self.flights);
            let same = map
                .get(&self.flight.idx)
                .is_some_and(|current| Arc::ptr_eq(current, &self.flight));
            if same {
                map.remove(&self.flight.idx);
            }
        }
    }
}

struct BufferInner {
    source: Arc<dyn MediaSource>,
    config: ReadAheadConfig,
    cache: Mutex<CacheState>,
    flights: Mutex<HashMap<u64, Arc<Flight>>>,
    semaphore: Arc<Semaphore>,
    foreground: Arc<Semaphore>,
    runs: Mutex<VecDeque<Run>>,
    meter: Mutex<Meter>,
    counters: Counters,
    health: Arc<HealthTracker>,
    retry_signal: watch::Sender<u64>,
    closed: CancellationToken,
    request_limit: Mutex<AdaptiveRequest>,
}

/// Chunked read-ahead buffer wrapping any [`MediaSource`].
///
/// Downloads for the same chunk are deduplicated, sequential reads prefetch
/// ahead while seeks cancel stale prefetches, and transient source errors are
/// retried with exponential backoff until the configured deadline.
#[derive(Clone)]
pub struct ReadAheadBuffer {
    inner: Arc<BufferInner>,
}

impl ReadAheadBuffer {
    /// Creates a buffer for `source` with the given configuration.
    pub fn new(source: Arc<dyn MediaSource>, config: ReadAheadConfig) -> Self {
        let parallel = config
            .max_prefetch_concurrency
            .min(source.max_parallel_reads())
            .max(1);
        let semaphore = Arc::new(Semaphore::new(parallel));
        let (retry_signal, _rx) = watch::channel(0u64);
        Self {
            inner: Arc::new(BufferInner {
                source,
                config,
                cache: Mutex::new(CacheState::new(config.max_cached_bytes)),
                flights: Mutex::new(HashMap::new()),
                semaphore,
                foreground: Arc::new(Semaphore::new(FOREGROUND_READS)),
                runs: Mutex::new(VecDeque::new()),
                meter: Mutex::new(Meter::new()),
                counters: Counters::default(),
                health: HealthTracker::new(),
                retry_signal,
                closed: CancellationToken::new(),
                request_limit: Mutex::new(AdaptiveRequest::new(config.chunk_size)),
            }),
        }
    }

    /// Total media length in bytes.
    pub fn content_length(&self) -> u64 {
        self.inner.source.content_length()
    }

    /// MIME type reported by the underlying source.
    pub fn content_type(&self) -> &str {
        self.inner.source.content_type()
    }

    /// Current health state of the underlying source.
    pub fn health(&self) -> SourceHealth {
        self.inner.health.current()
    }

    /// Subscribes to health state changes for this source.
    pub fn subscribe_health(&self) -> watch::Receiver<SourceHealth> {
        self.inner.health.subscribe()
    }

    /// What has been asked of the source. `slowest_ms` starts over.
    pub fn stats(&self) -> ReadStats {
        let counters = &self.inner.counters;
        let (reconnects, spent) = self.inner.source.reconnects();
        let link = self.inner.source.parallel_link();
        ReadStats {
            speed: lock(&self.inner.meter).rate(),
            link: link.map(|link| link.report()).unwrap_or_default(),
            bytes_read: counters.bytes_read.load(Ordering::Relaxed),
            requests: counters.requests.load(Ordering::Relaxed),
            timeouts: counters.timeouts.load(Ordering::Relaxed),
            wasted_bytes: counters.wasted_bytes.load(Ordering::Relaxed),
            slowest_ms: counters.slowest_ms.swap(0, Ordering::Relaxed),
            reconnects,
            reconnect_ms: spent.as_millis() as u64,
        }
    }

    /// Bytes per second of reading lately, zero while unknown.
    pub fn speed(&self) -> u64 {
        lock(&self.inner.meter).rate()
    }

    /// Tells a source that can read over several connections how badly its
    /// data is wanted.
    pub fn set_demand(&self, demand: Demand) {
        if let Some(link) = self.inner.source.parallel_link() {
            link.set_demand(demand);
        }
    }

    /// Skips the remaining backoff wait and asks again for everything still
    /// outstanding. Reads already sent are kept; whichever answers first wins.
    pub fn retry_now(&self) {
        self.inner.source.network_changed();
        let next = self.inner.retry_signal.borrow().wrapping_add(1);
        self.inner.retry_signal.send_replace(next);
        self.inner.health.reannounce();
    }

    /// Stops all in-flight downloads and wakes their waiters. The buffer cannot
    /// be reused after this call.
    pub fn close(&self) {
        self.inner.closed.cancel();
        let flights: Vec<Arc<Flight>> = {
            let mut map = lock(&self.inner.flights);
            map.drain().map(|(_, flight)| flight).collect()
        };
        for flight in flights {
            flight.cancel.cancel();
        }
    }

    /// Current number of bytes held in the cache.
    pub fn cached_bytes(&self) -> usize {
        lock(&self.inner.cache).total_bytes()
    }

    /// Reads up to `len` bytes starting at `offset`, using cached chunks and
    /// scheduling foreground-priority fetches as needed.
    pub async fn read_range(&self, offset: u64, len: usize) -> Result<Bytes, ProtocolError> {
        let total = self.inner.source.content_length();
        if offset >= total || len == 0 {
            return Ok(Bytes::new());
        }
        if !self.inner.config.prefetch_enabled {
            let capped = (len as u64).min(total - offset) as usize;
            return self.inner.read_passthrough(offset, capped).await;
        }
        let chunk_size = self.inner.config.chunk_size.max(1) as u64;
        let end = offset.saturating_add(len as u64).min(total);
        let mut chunks: Vec<Bytes> = Vec::new();
        let mut total_len = 0usize;
        let mut cursor = offset;
        while cursor < end {
            let idx = cursor / chunk_size;
            self.update_window(idx);
            let data = self.inner.get_chunk(idx, true).await?;
            let offset_in_chunk = (cursor % chunk_size) as usize;
            if offset_in_chunk >= data.len() {
                if cursor < total {
                    return Err(ProtocolError::Interrupted(format!(
                        "source returned {} bytes for chunk {idx}, short of offset {}",
                        data.len(),
                        offset_in_chunk
                    )));
                }
                break;
            }
            let remaining_in_range = (end - cursor) as usize;
            let available = data.len() - offset_in_chunk;
            let take = remaining_in_range.min(available);
            if take == 0 {
                break;
            }
            chunks.push(data.slice(offset_in_chunk..offset_in_chunk + take));
            total_len += take;
            cursor += take as u64;
        }
        if chunks.len() == 1 {
            return match chunks.pop() {
                Some(single) => Ok(single),
                None => Ok(Bytes::new()),
            };
        }
        let mut out = Vec::with_capacity(total_len);
        for chunk in chunks {
            out.extend_from_slice(&chunk);
        }
        Ok(Bytes::from(out))
    }

    /// How far to read ahead of a reader now at `chunk_idx`: nothing right
    /// after a seek, then doubling while it reads on, and no further than the
    /// source can fill in about a second.
    fn window(&self, chunk_idx: u64) -> u64 {
        let inner = &self.inner;
        let length = {
            let mut runs = lock(&inner.runs);
            let found = runs
                .iter()
                .position(|run| chunk_idx == run.at || Some(chunk_idx) == run.at.checked_add(1));
            let mut run = match found.and_then(|i| runs.remove(i)) {
                Some(run) => run,
                None => Run {
                    at: chunk_idx,
                    length: 0,
                },
            };
            if chunk_idx != run.at {
                run.at = chunk_idx;
                run.length = run.length.saturating_add(1);
            }
            let length = run.length;
            runs.push_front(run);
            runs.truncate(TRACKED_RUNS);
            length
        };
        if length == 0 {
            return 0;
        }
        let chunk_size = inner.config.chunk_size.max(1);
        let fill = match lock(&inner.meter).speed() {
            Some(speed) => {
                (speed * WINDOW_SPAN.as_secs_f64() / chunk_size as f64).ceil() as u64 + 1
            }
            None => 4,
        };
        let limit = inner
            .config
            .prefetch_chunks
            .min(inner.source.max_parallel_reads())
            .min(inner.config.max_cached_bytes / chunk_size / 2) as u64;
        let ramp = 1u64 << (length - 1).min(16);
        let lanes = inner.source.parallel_link().map_or(0, |link| link.lanes());
        let window = match lanes {
            0 | 1 => ramp.min(fill.max(2)),
            // Chunks arriving late must not shrink the window below what keeps
            // several connections busy.
            lanes => {
                let floor = lanes as u64 * CHUNKS_PER_LANE;
                ramp.max(floor).min(fill.max(floor))
            }
        };
        window.min(limit)
    }

    fn update_window(&self, chunk_idx: u64) {
        let ahead = self.window(chunk_idx);
        // Only what lies just ahead of this reader is still wanted: reads not
        // sent yet for any other position are dropped.
        let reach = self.inner.config.prefetch_chunks as u64;
        let wanted = |idx: u64| idx >= chunk_idx && idx <= chunk_idx.saturating_add(reach);
        let stale: Vec<Arc<Flight>> = {
            let map = lock(&self.inner.flights);
            map.iter()
                .filter(|(idx, _)| !wanted(**idx))
                .filter(|(_, flight)| !flight.in_air.load(Ordering::SeqCst))
                .filter(|(_, flight)| flight.foreground_waiters.load(Ordering::SeqCst) == 0)
                .map(|(_, flight)| Arc::clone(flight))
                .collect()
        };
        if !stale.is_empty() {
            let mut map = lock(&self.inner.flights);
            for flight in stale {
                flight.cancel.cancel();
                let same = map
                    .get(&flight.idx)
                    .is_some_and(|current| Arc::ptr_eq(current, &flight));
                if same {
                    map.remove(&flight.idx);
                }
            }
        }
        if ahead == 0 || self.inner.config.max_prefetch_concurrency == 0 {
            return;
        }
        let total = self.inner.source.content_length();
        let chunk_size = self.inner.config.chunk_size.max(1) as u64;
        let total_chunks = total.div_ceil(chunk_size);
        for step in 1..=ahead {
            let idx = match chunk_idx.checked_add(step) {
                Some(idx) => idx,
                None => break,
            };
            if idx >= total_chunks {
                break;
            }
            self.inner.ensure_prefetch(idx);
        }
    }
}

impl BufferInner {
    fn ensure_prefetch(self: &Arc<Self>, idx: u64) {
        let flight = {
            let mut map = lock(&self.flights);
            if map.contains_key(&idx) {
                return;
            }
            if lock(&self.cache).contains(idx) {
                return;
            }
            let cancel = self.closed.child_token();
            let flight = Arc::new(Flight::new(idx, cancel, true));
            map.insert(idx, Arc::clone(&flight));
            flight
        };
        self.spawn_flight(flight);
    }

    async fn get_chunk(
        self: &Arc<Self>,
        idx: u64,
        foreground: bool,
    ) -> Result<Bytes, ProtocolError> {
        loop {
            if self.closed.is_cancelled() {
                return Err(ProtocolError::Interrupted("source closed".to_string()));
            }
            {
                let mut cache = lock(&self.cache);
                if let Some(data) = cache.get(idx) {
                    return Ok(data);
                }
            }
            let flight = {
                let mut map = lock(&self.flights);
                let cache_hit = {
                    let mut cache = lock(&self.cache);
                    cache.get(idx)
                };
                if let Some(data) = cache_hit {
                    return Ok(data);
                }
                if let Some(existing) = map.get(&idx) {
                    let flight = Arc::clone(existing);
                    if foreground && !flight.priority.swap(true, Ordering::SeqCst) {
                        flight.priority_notify.notify_one();
                    }
                    flight
                } else {
                    let cancel = self.closed.child_token();
                    let created = Arc::new(Flight::new(idx, cancel, !foreground));
                    map.insert(idx, Arc::clone(&created));
                    self.spawn_flight(Arc::clone(&created));
                    created
                }
            };

            let guard = WaiterGuard::new(&self.flights, Arc::clone(&flight), foreground);
            let mut rx = flight.state.subscribe();
            let outcome = loop {
                let current = rx.borrow_and_update().clone();
                if let Some(outcome) = current {
                    break outcome;
                }
                if rx.changed().await.is_err() {
                    break Arc::new(FlightOutcome::Cancelled);
                }
            };
            drop(guard);
            match outcome.as_ref() {
                FlightOutcome::Ready(data) => return Ok(data.clone()),
                FlightOutcome::Failed(err) => return Err(err.duplicate()),
                FlightOutcome::Cancelled => {
                    if self.closed.is_cancelled() {
                        return Err(ProtocolError::Interrupted("source closed".to_string()));
                    }
                    continue;
                }
            }
        }
    }

    fn spawn_flight(self: &Arc<Self>, flight: Arc<Flight>) {
        let idx = flight.idx;
        let inner = Arc::clone(self);
        tokio::spawn(async move {
            inner.run_flight(flight, idx).await;
        });
    }

    async fn run_flight(self: Arc<Self>, flight: Arc<Flight>, idx: u64) {
        if flight.background && !flight.priority.load(Ordering::SeqCst) {
            let mut permit = None;
            let acquire = Arc::clone(&self.semaphore).acquire_owned();
            tokio::pin!(acquire);
            loop {
                tokio::select! {
                    biased;
                    _ = flight.cancel.cancelled() => {
                        self.finish_flight(&flight, idx, FlightOutcome::Cancelled, None);
                        return;
                    }
                    _ = flight.priority_notify.notified() => {
                        if flight.priority.load(Ordering::SeqCst) {
                            break;
                        }
                    }
                    result = &mut acquire => match result {
                        Ok(acquired) => {
                            permit = Some(acquired);
                            break;
                        }
                        Err(_) => {
                            self.finish_flight(&flight, idx, FlightOutcome::Cancelled, None);
                            return;
                        }
                    }
                }
            }
            self.download_chunk(&flight, idx).await;
            drop(permit);
        } else {
            let acquire = Arc::clone(&self.foreground).acquire_owned();
            let permit = tokio::select! {
                biased;
                _ = flight.cancel.cancelled() => {
                    self.finish_flight(&flight, idx, FlightOutcome::Cancelled, None);
                    return;
                }
                permit = acquire => permit,
            };
            self.download_chunk(&flight, idx).await;
            drop(permit);
        }
    }

    /// Waits for `read`, giving up when the source has delivered nothing for
    /// the silence limit. A second read joins it after a network change.
    async fn await_read(
        self: &Arc<Self>,
        flight: &Flight,
        idx: u64,
        offset: u64,
        len: usize,
        budget_end: Instant,
        retry_rx: &mut watch::Receiver<u64>,
    ) -> AttemptOutcome {
        let started = Instant::now();
        lock(&self.meter).started_reading();
        self.counters.requests.fetch_add(1, Ordering::Relaxed);
        flight.in_air.store(true, Ordering::SeqCst);
        let ceiling = started + self.config.read_timeout * CEILING_FACTOR;
        // A source that ends silent reads itself may know better, such as
        // that a disk is still spinning up.
        let own = self.source.silence_limit().unwrap_or_default();
        let silence = self.config.read_timeout.max(own);
        let mut first = self.source.read_at(offset, len);
        let mut second: Option<BoxFuture<'_, Result<Bytes, ProtocolError>>> = None;
        let outcome = loop {
            let heard = lock(&self.meter).last.max(started);
            let mut give_up = (heard + silence).min(ceiling);
            if heard == started {
                // Nothing at all since it was sent: the retry budget holds.
                give_up = give_up.min(budget_end);
            }
            let now = Instant::now();
            if now >= give_up {
                break AttemptOutcome::TimedOut;
            }
            let wake = give_up.min(now + Duration::from_millis(250));
            tokio::select! {
                biased;
                _ = flight.cancel.cancelled() => break AttemptOutcome::Cancelled,
                changed = retry_rx.changed() => {
                    drop(changed);
                    if second.is_some() {
                        break AttemptOutcome::RetryNow;
                    }
                    second = Some(self.source.read_at(offset, len));
                }
                res = &mut first => match (res, second.take()) {
                    (Err(err), Some(other)) if err.is_transient() => first = other,
                    (res, _) => break AttemptOutcome::Read(res),
                },
                res = async {
                    match second.as_mut() {
                        Some(read) => read.await,
                        None => std::future::pending().await,
                    }
                } => match res {
                    Err(err) if err.is_transient() => second = None,
                    res => break AttemptOutcome::Read(res),
                },
                _ = tokio::time::sleep_until(wake) => {
                    if self.source.is_unreachable() && !flight.orphaned() {
                        self.health.mark_reconnecting(idx, started, 1);
                    }
                }
            }
        };
        match &outcome {
            AttemptOutcome::Read(Ok(bytes)) => {
                lock(&self.meter).delivered(bytes.len());
                self.counters
                    .bytes_read
                    .fetch_add(bytes.len() as u64, Ordering::Relaxed);
            }
            AttemptOutcome::TimedOut => {
                self.counters.timeouts.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
        lock(&self.meter).stopped_reading();
        flight.in_air.store(false, Ordering::SeqCst);
        self.counters
            .slowest_ms
            .fetch_max(started.elapsed().as_millis() as u64, Ordering::Relaxed);
        outcome
    }

    async fn download_chunk(self: &Arc<Self>, flight: &Arc<Flight>, idx: u64) {
        let total = self.source.content_length();
        let chunk_size = self.config.chunk_size.max(1) as u64;
        let start = idx.saturating_mul(chunk_size);
        if start >= total {
            self.finish_flight(
                flight,
                idx,
                FlightOutcome::Ready(Bytes::new()),
                Some(Bytes::new()),
            );
            return;
        }
        let expected = ((total - start) as usize).min(self.config.chunk_size.max(1));
        let mut buffer: Vec<u8> = Vec::with_capacity(expected);
        let mut pos = start;
        let mut attempt: u32 = 0;
        let mut first_error_at: Option<Instant> = None;
        let mut last_error: Option<ProtocolError> = None;
        let mut deadline = Instant::now() + self.config.retry_timeout;
        let mut retry_rx = self.retry_signal.subscribe();
        let _ = retry_rx.borrow_and_update();

        loop {
            if buffer.len() >= expected {
                let data = Bytes::from(buffer);
                self.health.mark_success(idx);
                self.finish_flight(flight, idx, FlightOutcome::Ready(data.clone()), Some(data));
                return;
            }
            if flight.cancel.is_cancelled() {
                self.health.mark_cancelled(idx);
                self.finish_flight(flight, idx, FlightOutcome::Cancelled, None);
                return;
            }
            let now = Instant::now();
            if now >= deadline {
                let err = match last_error.take() {
                    Some(err) => err,
                    None => ProtocolError::Timeout(self.config.read_timeout),
                };
                self.health.mark_failed(idx, &err);
                self.finish_flight(flight, idx, FlightOutcome::Failed(Arc::new(err)), None);
                return;
            }
            let remaining = expected - buffer.len();
            let limit = lock(&self.request_limit).current_limit();
            let requested = remaining.min(limit).max(1);
            let outcome = self
                .await_read(flight, idx, pos, requested, deadline, &mut retry_rx)
                .await;

            let failure: ProtocolError = match outcome {
                AttemptOutcome::Cancelled => {
                    self.health.mark_cancelled(idx);
                    self.finish_flight(flight, idx, FlightOutcome::Cancelled, None);
                    return;
                }
                AttemptOutcome::RetryNow => {
                    attempt = 0;
                    first_error_at = None;
                    last_error = None;
                    deadline = Instant::now() + self.config.retry_timeout;
                    continue;
                }
                AttemptOutcome::TimedOut => ProtocolError::Timeout(self.config.read_timeout),
                AttemptOutcome::Read(Ok(bytes)) => {
                    let usable = bytes.len().min(requested);
                    if usable > 0 {
                        buffer.extend_from_slice(&bytes[..usable]);
                        pos = pos.saturating_add(usable as u64);
                        attempt = 0;
                        first_error_at = None;
                        last_error = None;
                        deadline = Instant::now() + self.config.retry_timeout;
                        self.health.mark_success(idx);
                        {
                            let mut adaptive = lock(&self.request_limit);
                            adaptive.on_success(self.config.chunk_size.max(1));
                        }
                        continue;
                    }
                    ProtocolError::Interrupted(format!("source returned no data at offset {pos}"))
                }
                AttemptOutcome::Read(Err(err)) => err,
            };

            if !failure.is_transient() {
                self.health.mark_failed(idx, &failure);
                self.finish_flight(flight, idx, FlightOutcome::Failed(Arc::new(failure)), None);
                return;
            }
            if flight.orphaned() {
                // Not worth asking again for something nobody wants.
                self.health.mark_cancelled(idx);
                self.finish_flight(flight, idx, FlightOutcome::Cancelled, None);
                return;
            }
            if matches!(failure, ProtocolError::Timeout(_)) {
                let mut adaptive = lock(&self.request_limit);
                adaptive.on_timeout(self.config.chunk_size.max(1));
            }
            let now = Instant::now();
            let since = *first_error_at.get_or_insert(now);
            attempt = attempt.saturating_add(1);
            self.health.mark_reconnecting(idx, since, attempt);
            last_error = Some(failure);
            if now >= deadline {
                let err = match last_error.take() {
                    Some(err) => err,
                    None => ProtocolError::Timeout(self.config.read_timeout),
                };
                self.health.mark_failed(idx, &err);
                self.finish_flight(flight, idx, FlightOutcome::Failed(Arc::new(err)), None);
                return;
            }
            let delay = retry_delay(attempt);
            let wake_at = now + delay;
            let sleep_until = if wake_at < deadline {
                wake_at
            } else {
                deadline
            };
            let retried = {
                let sleep = tokio::time::sleep_until(sleep_until);
                tokio::pin!(sleep);
                tokio::select! {
                    biased;
                    _ = flight.cancel.cancelled() => {
                        self.health.mark_cancelled(idx);
                        self.finish_flight(flight, idx, FlightOutcome::Cancelled, None);
                        return;
                    }
                    changed = retry_rx.changed() => {
                        drop(changed);
                        true
                    }
                    _ = &mut sleep => false,
                }
            };
            if retried {
                attempt = 0;
                first_error_at = None;
                last_error = None;
                deadline = Instant::now() + self.config.retry_timeout;
                continue;
            }
            let after = Instant::now();
            if after >= deadline {
                let err = match last_error.take() {
                    Some(err) => err,
                    None => ProtocolError::Timeout(self.config.read_timeout),
                };
                self.health.mark_failed(idx, &err);
                self.finish_flight(flight, idx, FlightOutcome::Failed(Arc::new(err)), None);
                return;
            }
        }
    }

    async fn read_passthrough(
        self: &Arc<Self>,
        offset: u64,
        len: usize,
    ) -> Result<Bytes, ProtocolError> {
        let mut attempt: u32 = 0;
        let mut first_error_at: Option<Instant> = None;
        let mut last_error: Option<ProtocolError> = None;
        let mut deadline = Instant::now() + self.config.retry_timeout;
        let mut retry_rx = self.retry_signal.subscribe();
        let _ = retry_rx.borrow_and_update();
        loop {
            if self.closed.is_cancelled() {
                self.health.mark_cancelled(PASSTHROUGH_HEALTH_KEY);
                return Err(ProtocolError::Interrupted("source closed".to_string()));
            }
            let now = Instant::now();
            if now >= deadline {
                let err = match last_error.take() {
                    Some(err) => err,
                    None => ProtocolError::Timeout(self.config.read_timeout),
                };
                self.health.mark_failed(PASSTHROUGH_HEALTH_KEY, &err);
                return Err(err);
            }
            let wait_budget = deadline.saturating_duration_since(now);
            let wait = self.config.read_timeout.min(wait_budget);
            if wait.is_zero() {
                let err = match last_error.take() {
                    Some(err) => err,
                    None => ProtocolError::Timeout(self.config.read_timeout),
                };
                self.health.mark_failed(PASSTHROUGH_HEALTH_KEY, &err);
                return Err(err);
            }
            let read_fut = self.source.read_at(offset, len);
            tokio::pin!(read_fut);
            let timeout_sleep = tokio::time::sleep(wait);
            tokio::pin!(timeout_sleep);
            let outcome = tokio::select! {
                biased;
                _ = self.closed.cancelled() => AttemptOutcome::Cancelled,
                changed = retry_rx.changed() => {
                    drop(changed);
                    AttemptOutcome::RetryNow
                }
                _ = &mut timeout_sleep => AttemptOutcome::TimedOut,
                res = &mut read_fut => AttemptOutcome::Read(res),
            };
            let failure = match outcome {
                AttemptOutcome::Cancelled => {
                    self.health.mark_cancelled(PASSTHROUGH_HEALTH_KEY);
                    return Err(ProtocolError::Interrupted("source closed".to_string()));
                }
                AttemptOutcome::RetryNow => {
                    attempt = 0;
                    first_error_at = None;
                    last_error = None;
                    deadline = Instant::now() + self.config.retry_timeout;
                    continue;
                }
                AttemptOutcome::TimedOut => ProtocolError::Timeout(self.config.read_timeout),
                AttemptOutcome::Read(Ok(bytes)) => {
                    self.health.mark_success(PASSTHROUGH_HEALTH_KEY);
                    return Ok(bytes);
                }
                AttemptOutcome::Read(Err(err)) => err,
            };
            if !failure.is_transient() {
                self.health.mark_failed(PASSTHROUGH_HEALTH_KEY, &failure);
                return Err(failure);
            }
            let now = Instant::now();
            let since = *first_error_at.get_or_insert(now);
            attempt = attempt.saturating_add(1);
            self.health
                .mark_reconnecting(PASSTHROUGH_HEALTH_KEY, since, attempt);
            last_error = Some(failure);
            if now >= deadline {
                let err = match last_error.take() {
                    Some(err) => err,
                    None => ProtocolError::Timeout(self.config.read_timeout),
                };
                self.health.mark_failed(PASSTHROUGH_HEALTH_KEY, &err);
                return Err(err);
            }
            let delay = retry_delay(attempt);
            let wake_at = now + delay;
            let sleep_until = if wake_at < deadline {
                wake_at
            } else {
                deadline
            };
            let retried = {
                let sleep = tokio::time::sleep_until(sleep_until);
                tokio::pin!(sleep);
                tokio::select! {
                    biased;
                    _ = self.closed.cancelled() => {
                        self.health.mark_cancelled(PASSTHROUGH_HEALTH_KEY);
                        return Err(ProtocolError::Interrupted("source closed".to_string()));
                    }
                    changed = retry_rx.changed() => {
                        drop(changed);
                        true
                    }
                    _ = &mut sleep => false,
                }
            };
            if retried {
                attempt = 0;
                first_error_at = None;
                last_error = None;
                deadline = Instant::now() + self.config.retry_timeout;
                continue;
            }
            let after = Instant::now();
            if after >= deadline {
                let err = match last_error.take() {
                    Some(err) => err,
                    None => ProtocolError::Timeout(self.config.read_timeout),
                };
                self.health.mark_failed(PASSTHROUGH_HEALTH_KEY, &err);
                return Err(err);
            }
        }
    }

    fn finish_flight(
        &self,
        flight: &Arc<Flight>,
        idx: u64,
        outcome: FlightOutcome,
        cache_data: Option<Bytes>,
    ) {
        if let Some(data) = cache_data {
            let waiting = flight.waiters.load(Ordering::SeqCst) > 0;
            let wasted = lock(&self.cache).insert(idx, data, waiting);
            self.counters
                .wasted_bytes
                .fetch_add(wasted as u64, Ordering::Relaxed);
        }
        {
            let mut map = lock(&self.flights);
            flight.finished.store(true, Ordering::SeqCst);
            let same = map
                .get(&idx)
                .is_some_and(|current| Arc::ptr_eq(current, flight));
            if same {
                map.remove(&idx);
            }
        }
        flight.state.send_replace(Some(Arc::new(outcome)));
    }
}

fn retry_delay(attempt: u32) -> Duration {
    match attempt {
        1 => Duration::from_millis(500),
        2 => Duration::from_secs(1),
        3 => Duration::from_secs(2),
        _ => Duration::from_secs(4),
    }
}
