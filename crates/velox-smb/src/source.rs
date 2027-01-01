use bytes::Bytes;
use futures_util::future::try_join_all;
use smb2::pack::FileTime;
use smb2::FileReader;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{watch, Mutex};
use tokio::time::{timeout, Instant};
use velox_protocol::source::BoxFuture;
use velox_protocol::{LinkState, MediaSource, ProtocolError};

use crate::config::SmbConfig;
use crate::error::{map_smb_error, ErrorPhase};
use crate::lanes::Lanes;
use crate::pool::{Live, LiveHandle, SlotLease};

/// Maximum number of SMB READ requests sent at once for one logical read.
pub(crate) const MAX_PARALLEL_READS: usize = 4;
/// Reads worth having outstanding on one file.
const WINDOW_READS: usize = 16;
/// Silence after which a second connection is tried beside the first.
const HEDGE_AFTER: Duration = Duration::from_secs(3);
/// The same, once a slow server has shown it can be silent for longer.
const HEDGE_AFTER_MOST: Duration = Duration::from_secs(12);
/// Silence that makes a connection suspect right after a network change.
const HEDGE_AFTER_CHANGE: Duration = Duration::from_secs(1);
const DIAL_LIMIT: Duration = Duration::from_secs(5);
const HEDGE_PAUSE: Duration = Duration::from_secs(3);
/// A read ends after this many time limits without data, even while new
/// connections are still accepted.
const SILENCE_CEILING: u32 = 6;
const WATCH_TICK: Duration = Duration::from_millis(200);

pub(crate) enum ReadFailure {
    Smb(smb2::Error),
    Short,
    /// Nothing arrived for the whole time limit and no new connection could be made.
    Silent,
}

/// Splits a logical read into requests no larger than the server's read cap.
pub(crate) fn split_read(offset: u64, len: usize, max_read: u32) -> Vec<(u64, usize)> {
    if len == 0 {
        return Vec::new();
    }
    let cap = (max_read.max(1)) as usize;
    let mut chunks = Vec::new();
    let mut pos = offset;
    let mut remaining = len;
    while remaining > 0 {
        let take = remaining.min(cap);
        chunks.push((pos, take));
        pos = pos.saturating_add(take as u64);
        remaining -= take;
    }
    chunks
}

async fn fetch_chunks_with<F, Fut>(
    chunks: Vec<(u64, usize)>,
    mut fetch: F,
) -> Result<Vec<u8>, (Vec<u8>, ReadFailure)>
where
    F: FnMut(u64, usize) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, smb2::Error>>,
{
    let mut out = Vec::new();
    for group in chunks.chunks(MAX_PARALLEL_READS) {
        let futures = group.iter().map(|(off, take)| fetch(*off, *take));
        let results = match try_join_all(futures).await {
            Ok(results) => results,
            Err(err) => return Err((out, ReadFailure::Smb(err))),
        };
        for (data, (_, expected)) in results.into_iter().zip(group.iter()) {
            if data.len() != *expected {
                return Err((out, ReadFailure::Short));
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(out)
}

pub(crate) async fn read_all_with_reader(
    reader: &Arc<FileReader>,
    max_read: u32,
    offset: u64,
    len: usize,
) -> Result<Vec<u8>, (Vec<u8>, ReadFailure)> {
    let chunks = split_read(offset, len, max_read);
    fetch_chunks_with(chunks, |off, take| {
        let reader = Arc::clone(reader);
        async move { reader.read_at(off, take as u64).await }
    })
    .await
}

type Read = Result<Vec<u8>, (Vec<u8>, ReadFailure)>;

/// How the connection under a file has been doing.
struct Link {
    last_data: StdMutex<Instant>,
    hedge_after: StdMutex<Duration>,
    next_hedge: StdMutex<Instant>,
    hedging: AtomicBool,
    changed_network: AtomicBool,
    unreachable: AtomicBool,
    /// Counts the connections adopted while reads were waiting.
    moved: watch::Sender<u64>,
    reconnects: AtomicU64,
    reconnect_ms: AtomicU64,
}

impl Link {
    fn new() -> Self {
        Self {
            last_data: StdMutex::new(Instant::now()),
            hedge_after: StdMutex::new(HEDGE_AFTER),
            next_hedge: StdMutex::new(Instant::now()),
            hedging: AtomicBool::new(false),
            changed_network: AtomicBool::new(false),
            unreachable: AtomicBool::new(false),
            moved: watch::channel(0).0,
            reconnects: AtomicU64::new(0),
            reconnect_ms: AtomicU64::new(0),
        }
    }

    fn heard(&self) {
        *locked(&self.last_data) = Instant::now();
        self.unreachable.store(false, Ordering::SeqCst);
        self.changed_network.store(false, Ordering::SeqCst);
    }

    fn reconnected(&self, since: Instant) {
        self.reconnects.fetch_add(1, Ordering::Relaxed);
        self.reconnect_ms
            .fetch_add(since.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    /// How long a read begun at `waiting_since` has gone without any data.
    fn quiet(&self, waiting_since: Instant) -> Duration {
        locked(&self.last_data).max(waiting_since).elapsed()
    }

    /// Claims the one hedge a file may have, if the silence calls for it.
    ///
    /// `unproven_most` bounds the wait only while no hedge has turned out to be
    /// needless: early enough to know by the time limit. A server that has
    /// shown it can be silent for longer is not asked twice that soon.
    fn start_hedge(&self, waiting_since: Instant, unproven_most: Duration) -> Option<Hedging<'_>> {
        let quiet = self.quiet(waiting_since);
        let learned = *locked(&self.hedge_after);
        let limit = if self.changed_network.load(Ordering::SeqCst) {
            HEDGE_AFTER_CHANGE
        } else if learned == HEDGE_AFTER {
            learned.min(unproven_most)
        } else {
            learned
        };
        if quiet < limit || Instant::now() < *locked(&self.next_hedge) {
            return None;
        }
        // Built only when the claim succeeds: dropping one releases it.
        (!self.hedging.swap(true, Ordering::SeqCst)).then(|| Hedging(self))
    }
}

/// Held while a second connection is being tried; also releases on drop.
struct Hedging<'a>(&'a Link);

impl Drop for Hedging<'_> {
    fn drop(&mut self) {
        *locked(&self.0.next_hedge) = Instant::now() + HEDGE_PAUSE;
        self.0.hedging.store(false, Ordering::SeqCst);
    }
}

fn locked<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What a hedge brought back: a working connection with the bytes it read.
struct Hedged {
    live: Arc<Live>,
    reader: Arc<FileReader>,
    data: Vec<u8>,
}

/// Why a second connection brought nothing back.
enum Miss {
    /// Not reached, or still silent: worth waiting and trying again.
    NotYet,
    /// The server answered, and the answer is no.
    Refused,
}

impl Miss {
    fn from_error(error: &ProtocolError) -> Self {
        if is_connection_error(error) {
            Self::NotYet
        } else {
            Self::Refused
        }
    }
}

/// Whether a read failed only because nothing came back in time.
fn is_silence(failure: &ReadFailure) -> bool {
    matches!(
        failure,
        ReadFailure::Silent
            | ReadFailure::Smb(smb2::Error::Timeout | smb2::Error::ServerUnresponsive { .. })
    )
}

struct SourceState {
    reader: Option<Arc<FileReader>>,
    generation: u64,
    max_read: u32,
    needs_reopen: bool,
    changed: bool,
}

pub(crate) struct SmbMediaSource {
    inner: Arc<SourceInner>,
}

struct SourceInner {
    config: Arc<SmbConfig>,
    lease: SlotLease,
    rel_path: String,
    size: u64,
    modified: FileTime,
    mime: String,
    state: Mutex<SourceState>,
    reopen_lock: Mutex<()>,
    link: Link,
    lanes: Lanes,
}

impl SmbMediaSource {
    pub(crate) fn new(
        config: Arc<SmbConfig>,
        lease: SlotLease,
        live: LiveHandle,
        reader: FileReader,
        rel_path: String,
        mime: String,
    ) -> Self {
        let info = reader.info();
        let size = info.size;
        let modified = info.modified;
        let state = SourceState {
            reader: Some(Arc::new(reader)),
            generation: live.generation,
            max_read: live.max_read,
            needs_reopen: false,
            changed: false,
        };
        let lanes = Lanes::new(live.conn.estimated_rtt().unwrap_or_default());
        let source = Self {
            inner: Arc::new(SourceInner {
                config,
                lease,
                rel_path,
                size,
                modified,
                mime,
                state: Mutex::new(state),
                reopen_lock: Mutex::new(()),
                link: Link::new(),
                lanes,
            }),
        };
        let inner = Arc::downgrade(&source.inner);
        source.inner.lanes.link.on_sated(move || {
            if let Some(inner) = inner.upgrade() {
                inner.lanes.step();
            }
        });
        source
    }
}

impl MediaSource for SmbMediaSource {
    fn content_length(&self) -> u64 {
        self.inner.size
    }

    fn content_type(&self) -> &str {
        &self.inner.mime
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { inner.read_at(offset, len).await })
    }

    fn max_parallel_reads(&self) -> usize {
        WINDOW_READS
    }

    fn silence_limit(&self) -> Option<Duration> {
        Some(self.inner.config.timeout * SILENCE_CEILING)
    }

    fn is_unreachable(&self) -> bool {
        self.inner.link.unreachable.load(Ordering::SeqCst)
    }

    fn network_changed(&self) {
        self.inner.lanes.abandon();
        let link = &self.inner.link;
        link.changed_network.store(true, Ordering::SeqCst);
        *locked(&link.next_hedge) = Instant::now();
    }

    fn reconnects(&self) -> (u64, Duration) {
        let link = &self.inner.link;
        (
            link.reconnects.load(Ordering::Relaxed),
            Duration::from_millis(link.reconnect_ms.load(Ordering::Relaxed)),
        )
    }

    fn parallel_link(&self) -> Option<Arc<LinkState>> {
        Some(Arc::clone(&self.inner.lanes.link))
    }
}

impl SourceInner {
    async fn read_at(self: &Arc<Self>, offset: u64, len: usize) -> Result<Bytes, ProtocolError> {
        if offset >= self.size || len == 0 {
            return Ok(Bytes::new());
        }
        let to_read = (len as u64).min(self.size - offset) as usize;
        let (lane, ticket) = self.lanes.pick(to_read);
        let ticket = match lane {
            None => ticket,
            Some(lane) => match lane.read(offset, to_read).await {
                Some(data) => {
                    ticket.brought(data.len());
                    self.count_lanes();
                    return Ok(Bytes::from(data));
                }
                // Read again on the first, and nobody need know.
                None => {
                    drop(ticket);
                    self.lanes.lose(&lane);
                    self.lanes.ticket(None, to_read)
                }
            },
        };
        let result = self.read_first(offset, to_read).await;
        ticket.brought(result.as_ref().map_or(0, Bytes::len));
        self.count_lanes();
        result
    }

    /// Opens or closes extra connections as the policy now sees it.
    fn count_lanes(self: &Arc<Self>) {
        if !self.lanes.step() {
            return;
        }
        let inner = Arc::downgrade(self);
        tokio::spawn(async move {
            let Some(inner) = inner.upgrade() else {
                return;
            };
            match inner.open_lane().await {
                Some((live, reader)) => inner.lanes.opened(live, reader),
                None => inner.lanes.open_failed(),
            }
        });
    }

    async fn open_lane(&self) -> Option<(Arc<Live>, Arc<FileReader>)> {
        let live = timeout(DIAL_LIMIT, self.lease.dial_extra())
            .await
            .ok()?
            .ok()?;
        let tree = Arc::new(live.tree.clone());
        let opened = tree.open_file_reader(live.conn.clone(), &self.rel_path);
        let reader = timeout(self.config.timeout, opened).await.ok()?.ok()?;
        let info = reader.info();
        let same = !info.is_directory && info.size == self.size && info.modified == self.modified;
        same.then(|| (live, Arc::new(reader)))
    }

    /// A read over the first connection, reconnecting as needed.
    async fn read_first(&self, offset: u64, to_read: usize) -> Result<Bytes, ProtocolError> {
        let mut retried = false;
        loop {
            let (reader, generation, max_read) = self.ensure_reader().await?;
            let (data, failure) = match self.watched_read(reader, max_read, offset, to_read).await {
                Ok(data) => return Ok(Bytes::from(data)),
                Err(failed) => failed,
            };
            let is_short = matches!(failure, ReadFailure::Short);
            let mapped = match failure {
                ReadFailure::Short => ProtocolError::Interrupted("short read from SMB".into()),
                ReadFailure::Smb(err) => map_smb_error(err, ErrorPhase::Read, self.config.timeout),
                ReadFailure::Silent => ProtocolError::Timeout(self.config.timeout),
            };
            let lost = is_connection_error(&mapped);
            if lost || is_short {
                self.mark_stale(generation).await;
            }
            if !data.is_empty() {
                return Ok(Bytes::from(data));
            }
            // One lost connection is not worth telling anyone about.
            // A time-out has already had its time, and is not asked again here.
            if lost && !is_short && !retried && !matches!(mapped, ProtocolError::Timeout(_)) {
                retried = true;
                continue;
            }
            return Err(mapped);
        }
    }

    /// Reads through `reader` for as long as it takes. There is no limit on the
    /// total time: a slow link gets there in the end. Silence brings in a
    /// second connection, and whichever delivers first is used. When that one
    /// cannot be made either, the read gives up after the configured time.
    async fn watched_read(
        &self,
        reader: Arc<FileReader>,
        max_read: u32,
        offset: u64,
        len: usize,
    ) -> Read {
        let since = Instant::now();
        let mut moved = self.link.moved.subscribe();
        let first = read_all_with_reader(&reader, max_read, offset, len);
        tokio::pin!(first);
        let mut first_failed = None;
        let mut newer: Option<BoxFuture<'_, Read>> = None;
        let mut hedge: Option<BoxFuture<'_, Result<Hedged, Miss>>> = None;
        let mut tick = tokio::time::interval(WATCH_TICK);
        loop {
            tokio::select! {
                biased;
                result = &mut first, if first_failed.is_none() => match result {
                    Ok(data) => {
                        self.link.heard();
                        if hedge.is_some() {
                            // Silent for a while but alive after all.
                            let mut after = locked(&self.link.hedge_after);
                            *after = (*after * 2).min(HEDGE_AFTER_MOST);
                        }
                        return Ok(data);
                    }
                    // A second connection on its way gets its turn first, and
                    // silence is no answer: the server may only be slow.
                    Err(failed)
                        if newer.is_none() && hedge.is_none() && !is_silence(&failed.1) =>
                    {
                        return Err(failed)
                    }
                    Err(failed) => first_failed = Some(failed),
                },
                result = pending_or(&mut newer) => match result {
                    Ok(data) => {
                        self.link.heard();
                        return Ok(data);
                    }
                    Err(failed) => match first_failed.take() {
                        Some(earlier) => return Err(earlier),
                        None => {
                            newer = None;
                            drop(failed);
                        }
                    },
                },
                found = pending_or(&mut hedge) => {
                    hedge = None;
                    match found {
                        Ok(found) => {
                            self.link.heard();
                            *locked(&self.link.hedge_after) = HEDGE_AFTER;
                            self.adopt(found.live, found.reader, since).await;
                            return Ok(found.data);
                        }
                        Err(Miss::Refused) if newer.is_none() => {
                            if let Some(failed) = first_failed.take() {
                                return Err(failed);
                            }
                        }
                        // The tick below says how long to keep trying.
                        Err(_) => {}
                    }
                }
                changed = moved.changed() => {
                    if changed.is_ok() {
                        if let Ok((reader, _, max_read)) = self.ensure_reader().await {
                            newer = Some(Box::pin(async move {
                                read_all_with_reader(&reader, max_read, offset, len).await
                            }));
                        }
                    }
                }
                _ = tick.tick() => {
                    // By silence, never by how long the read has taken in all.
                    let quiet = self.link.quiet(since);
                    let gone = self.link.unreachable.load(Ordering::SeqCst)
                        && quiet >= self.config.timeout;
                    if gone || quiet >= self.config.timeout * SILENCE_CEILING {
                        let silent = (Vec::new(), ReadFailure::Silent);
                        return Err(first_failed.take().unwrap_or(silent));
                    }
                    if hedge.is_none() && newer.is_none() {
                        let half = self.config.timeout / 2;
                        if let Some(claim) = self.link.start_hedge(since, half) {
                            hedge = Some(Box::pin(self.hedged_read(claim, offset, len)));
                        }
                    }
                }
            }
        }
    }

    async fn hedged_read(
        &self,
        _claim: Hedging<'_>,
        offset: u64,
        len: usize,
    ) -> Result<Hedged, Miss> {
        // Only a failure to connect and sign in says the server cannot be
        // reached. Past that a disk may be spinning up: slow is not gone, and
        // the silence ceiling of the read is the only limit.
        let limit = DIAL_LIMIT.min(self.config.timeout / 2);
        let live = match timeout(limit, self.lease.dial()).await {
            Ok(Ok(live)) => live,
            Ok(Err(error)) if !is_connection_error(&error) => return Err(Miss::Refused),
            _ => {
                self.link.unreachable.store(true, Ordering::SeqCst);
                return Err(Miss::NotYet);
            }
        };
        self.link.unreachable.store(false, Ordering::SeqCst);
        let map = |err| map_smb_error(err, ErrorPhase::Read, self.config.timeout);
        let tree = Arc::new(live.tree.clone());
        let reader = tree
            .open_file_reader(live.conn.clone(), &self.rel_path)
            .await
            .map_err(|err| Miss::from_error(&map(err)))?;
        let info = reader.info();
        if info.is_directory || info.size != self.size || info.modified != self.modified {
            return Err(Miss::Refused);
        }
        let reader = Arc::new(reader);
        let data = read_all_with_reader(&reader, live.max_read, offset, len)
            .await
            .map_err(|(_, failure)| match failure {
                ReadFailure::Smb(err) => Miss::from_error(&map(err)),
                ReadFailure::Short | ReadFailure::Silent => Miss::NotYet,
            })?;
        Ok(Hedged { live, reader, data })
    }

    async fn adopt(&self, live: Arc<Live>, reader: Arc<FileReader>, since: Instant) {
        let generation = self.lease.adopt(&live).await;
        {
            let mut state = self.state.lock().await;
            state.reader = Some(reader);
            state.generation = generation;
            state.max_read = live.max_read;
            state.needs_reopen = false;
        }
        self.link.reconnected(since);
        self.link.moved.send_modify(|count| *count += 1);
    }

    async fn mark_stale(&self, generation: u64) {
        let mut state = self.state.lock().await;
        if state.generation == generation && state.reader.is_some() {
            state.needs_reopen = true;
        }
    }

    async fn ensure_reader(&self) -> Result<(Arc<FileReader>, u64, u32), ProtocolError> {
        {
            let state = self.state.lock().await;
            if state.changed {
                return Err(ProtocolError::SourceChanged);
            }
            if !state.needs_reopen {
                if let Some(reader) = &state.reader {
                    return Ok((Arc::clone(reader), state.generation, state.max_read));
                }
            }
        }

        let _reopen_guard = self.reopen_lock.lock().await;
        {
            let state = self.state.lock().await;
            if state.changed {
                return Err(ProtocolError::SourceChanged);
            }
            if !state.needs_reopen {
                if let Some(reader) = &state.reader {
                    return Ok((Arc::clone(reader), state.generation, state.max_read));
                }
            }
        }

        let failed_generation = {
            let state = self.state.lock().await;
            state.generation
        };
        let since = Instant::now();
        let live = self.lease.reconnect(failed_generation).await?;
        let tree = Arc::new(live.tree.clone());
        // The library ends this at the time limit on a connection that has
        // stopped answering; a slow disk behind a live one gets longer.
        let opened = timeout(
            self.config.timeout * SILENCE_CEILING,
            tree.open_file_reader(live.conn.clone(), &self.rel_path),
        )
        .await;
        let reader = match opened {
            Err(_) => {
                self.lease.invalidate(live.generation).await;
                let mut state = self.state.lock().await;
                state.generation = live.generation;
                state.needs_reopen = true;
                return Err(ProtocolError::Interrupted("reconnect timed out".into()));
            }
            Ok(Err(err)) => {
                let mapped = map_smb_error(err, ErrorPhase::Read, self.config.timeout);
                if is_connection_error(&mapped) {
                    self.lease.invalidate(live.generation).await;
                    let mut state = self.state.lock().await;
                    state.generation = live.generation;
                    state.needs_reopen = true;
                }
                return Err(mapped);
            }
            Ok(Ok(reader)) => reader,
        };

        let info = reader.info();
        if info.is_directory {
            let _ = reader.close().await;
            return Err(ProtocolError::Unsupported(
                "path is not a regular file".into(),
            ));
        }
        if info.size != self.size || info.modified != self.modified {
            let _ = reader.close().await;
            let mut state = self.state.lock().await;
            state.reader = None;
            state.changed = true;
            state.needs_reopen = false;
            self.lanes.abandon();
            return Err(ProtocolError::SourceChanged);
        }

        let reader = Arc::new(reader);
        {
            let mut state = self.state.lock().await;
            state.reader = Some(Arc::clone(&reader));
            state.generation = live.generation;
            state.max_read = live.max_read;
            state.needs_reopen = false;
        }
        self.link.reconnected(since);
        Ok((reader, live.generation, live.max_read))
    }
}

async fn pending_or<T>(future: &mut Option<BoxFuture<'_, T>>) -> T {
    match future {
        Some(future) => future.await,
        None => std::future::pending().await,
    }
}

fn is_connection_error(err: &ProtocolError) -> bool {
    matches!(
        err,
        ProtocolError::Interrupted(_) | ProtocolError::Unreachable(_) | ProtocolError::Timeout(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use velox_protocol::ErrorCategory;

    /// A link that has been quiet for `quiet`, having learned `learned`.
    fn quiet_link(quiet: Duration, learned: Duration) -> (Link, Instant) {
        let link = Link::new();
        let since = Instant::now() - quiet;
        *locked(&link.last_data) = since;
        *locked(&link.hedge_after) = learned;
        (link, since)
    }

    #[test]
    fn only_one_second_connection_is_tried_at_a_time() {
        let (link, since) = quiet_link(Duration::from_secs(8), HEDGE_AFTER);
        let most = Duration::from_secs(5);
        let held = link.start_hedge(since, most);
        assert!(held.is_some());
        // Other reads of the same file ask while it is still on its way.
        for _ in 0..3 {
            *locked(&link.next_hedge) = Instant::now();
            assert!(link.start_hedge(since, most).is_none());
        }
    }

    #[test]
    fn a_server_that_proved_slow_is_not_asked_twice_as_soon() {
        let most = Duration::from_secs(5);
        let (link, since) = quiet_link(Duration::from_secs(8), HEDGE_AFTER_MOST);
        assert!(link.start_hedge(since, most).is_none());
        let (link, since) = quiet_link(Duration::from_secs(13), HEDGE_AFTER_MOST);
        assert!(link.start_hedge(since, most).is_some());
        // Nothing learned yet: early enough to know by the time limit.
        let (link, since) = quiet_link(Duration::from_secs(2), HEDGE_AFTER);
        assert!(link.start_hedge(since, Duration::from_secs(1)).is_some());
    }

    #[test]
    fn splits_large_reads_at_server_limit() {
        assert_eq!(split_read(0, 0, 1024), Vec::new());
        assert_eq!(split_read(100, 1024, 1024), vec![(100, 1024)]);
        assert_eq!(
            split_read(100, 2500, 1024),
            vec![(100, 1024), (1124, 1024), (2148, 452)]
        );
        assert_eq!(
            split_read(4 * 1024 * 1024 * 1024 + 7, 10, 4),
            vec![
                (4 * 1024 * 1024 * 1024 + 7, 4),
                (4 * 1024 * 1024 * 1024 + 11, 4),
                (4 * 1024 * 1024 * 1024 + 15, 2),
            ]
        );
        assert_eq!(split_read(5, 10, 0).len(), 10);
    }

    #[test]
    fn connection_error_marks_reopen() {
        assert!(is_connection_error(&ProtocolError::Interrupted(
            "lost".into()
        )));
        assert!(is_connection_error(&ProtocolError::Unreachable(
            "down".into()
        )));
        assert!(!is_connection_error(&ProtocolError::NotFound(
            "gone".into()
        )));
        assert_eq!(
            ProtocolError::SourceChanged.category(),
            ErrorCategory::SourceChanged
        );
    }
    #[tokio::test]
    async fn later_group_failure_returns_contiguous_prefix() {
        let chunks = split_read(0, 6 * 1024, 1024);
        let result = fetch_chunks_with(chunks, |off, take| async move {
            if off >= 5 * 1024 {
                Err(smb2::Error::Disconnected)
            } else {
                Ok(vec![0x5a; take])
            }
        })
        .await;
        let (data, failure) = result.expect_err("second group must fail");
        assert_eq!(data.len(), 4 * 1024);
        assert!(matches!(failure, ReadFailure::Smb(_)));
    }

    #[tokio::test]
    async fn first_group_failure_returns_no_data() {
        let chunks = split_read(0, 2 * 1024, 1024);
        let result = fetch_chunks_with(chunks, |_off, _take| async move {
            Err::<Vec<u8>, smb2::Error>(smb2::Error::Disconnected)
        })
        .await;
        let (data, _failure) = result.expect_err("first group must fail");
        assert!(data.is_empty());
    }
}
