use crate::error::{ErrorCategory, ProtocolError};
use crate::lock;
use crate::source::MediaSource;
use bytes::Bytes;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{watch, Notify, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const MIN_REQUEST_BYTES: usize = 256 * 1024;
const RECOVERY_SUCCESSES: u32 = 2;
const PASSTHROUGH_HEALTH_KEY: u64 = u64::MAX;

/// Settings for [`ReadAheadBuffer`].
#[derive(Debug, Clone, Copy)]
pub struct ReadAheadConfig {
    /// Fixed chunk size in bytes (default: 1 MiB).
    pub chunk_size: usize,
    /// Retained for source compatibility; cache capacity is governed by
    /// `max_cached_bytes`.
    pub max_cached_chunks: usize,
    /// Number of sequential chunks to prefetch ahead (default: 3).
    pub prefetch_chunks: usize,
    /// Maximum bytes kept in the chunk cache (default: 16 MiB).
    pub max_cached_bytes: usize,
    /// Maximum concurrent background prefetch downloads (default: 2).
    pub max_prefetch_concurrency: usize,
    /// Enables caching and background read-ahead. Set to `false` for a direct
    /// passthrough (`ReadAheadConfig::passthrough()`).
    pub prefetch_enabled: bool,
    /// Total time budget for retrying transient errors before failing
    /// (default: 45 seconds).
    pub retry_timeout: Duration,
    /// Maximum time to wait for a single source read before treating it as a
    /// timed-out transient failure (default: 15 seconds).
    pub read_timeout: Duration,
}

impl Default for ReadAheadConfig {
    fn default() -> Self {
        Self {
            chunk_size: 1024 * 1024,
            max_cached_chunks: 16,
            prefetch_chunks: 3,
            max_cached_bytes: 16 * 1024 * 1024,
            max_prefetch_concurrency: 2,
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
            Some(entry.data.clone())
        } else {
            None
        }
    }

    fn insert(&mut self, idx: u64, data: Bytes) {
        if self.max_bytes == 0 || data.len() > self.max_bytes {
            return;
        }
        if self.entries.contains_key(&idx) {
            return;
        }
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
                    }
                }
                None => return,
            }
        }
        self.tick = self.tick.wrapping_add(1);
        let len = data.len();
        self.entries.insert(
            idx,
            CacheEntry {
                data,
                last_used: self.tick,
            },
        );
        self.total_bytes += len;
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
        }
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
        let should_cancel = !self.flight.background
            && self.flight.waiters.load(Ordering::SeqCst) == 0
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
        let semaphore = Arc::new(Semaphore::new(config.max_prefetch_concurrency.max(1)));
        let (retry_signal, _rx) = watch::channel(0u64);
        Self {
            inner: Arc::new(BufferInner {
                source,
                config,
                cache: Mutex::new(CacheState::new(config.max_cached_bytes)),
                flights: Mutex::new(HashMap::new()),
                semaphore,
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

    /// Skips the remaining backoff wait and interrupts any in-flight read so
    /// the request is retried immediately.
    pub fn retry_now(&self) {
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

    fn update_window(&self, chunk_idx: u64) {
        let prefetch = self.inner.config.prefetch_chunks as u64;
        let window_end = chunk_idx.saturating_add(prefetch);
        let stale: Vec<Arc<Flight>> = {
            let map = lock(&self.inner.flights);
            map.iter()
                .filter(|(idx, _)| **idx < chunk_idx || **idx > window_end)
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
        if prefetch == 0 || self.inner.config.max_prefetch_concurrency == 0 {
            return;
        }
        let total = self.inner.source.content_length();
        let chunk_size = self.inner.config.chunk_size.max(1) as u64;
        let total_chunks = total.div_ceil(chunk_size);
        for step in 1..=prefetch {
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
            {
                let mut cache = lock(&self.cache);
                if cache.get(idx).is_some() {
                    return;
                }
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
            self.download_chunk(&flight, idx).await;
        }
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
            let wait_budget = deadline.saturating_duration_since(now);
            let wait = self.config.read_timeout.min(wait_budget);
            if wait.is_zero() {
                let err = match last_error.take() {
                    Some(err) => err,
                    None => ProtocolError::Timeout(self.config.read_timeout),
                };
                self.health.mark_failed(idx, &err);
                self.finish_flight(flight, idx, FlightOutcome::Failed(Arc::new(err)), None);
                return;
            }

            let read_fut = self.source.read_at(pos, requested);
            tokio::pin!(read_fut);
            let timeout_sleep = tokio::time::sleep(wait);
            tokio::pin!(timeout_sleep);
            let outcome = tokio::select! {
                biased;
                _ = flight.cancel.cancelled() => AttemptOutcome::Cancelled,
                changed = retry_rx.changed() => {
                    drop(changed);
                    AttemptOutcome::RetryNow
                }
                _ = &mut timeout_sleep => AttemptOutcome::TimedOut,
                res = &mut read_fut => AttemptOutcome::Read(res),
            };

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
            let mut cache = lock(&self.cache);
            cache.insert(idx, data);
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
