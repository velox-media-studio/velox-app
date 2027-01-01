//! The buffer in front of a slow or broken link, on a paused clock.

use bytes::Bytes;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use velox_protocol::source::BoxFuture;
use velox_protocol::{MediaSource, ProtocolError, ReadAheadBuffer, ReadAheadConfig, SourceHealth};

const CHUNK: usize = 256 * 1024;

fn patterned(len: usize) -> Bytes {
    (0..len)
        .map(|i| (i.wrapping_mul(31) ^ (i >> 11)) as u8)
        .collect::<Vec<_>>()
        .into()
}

/// One link shared by all reads: each takes its turn for as long as its bytes
/// need at `rate`.
struct Link {
    data: Bytes,
    rate: usize,
    turn: tokio::sync::Mutex<()>,
    calls: AtomicUsize,
    running: Arc<AtomicUsize>,
    refuse: bool,
    /// Nothing comes back until this long after the first request.
    asleep: Duration,
    patience: Option<Duration>,
    first_call: std::sync::OnceLock<tokio::time::Instant>,
}

impl Link {
    fn new(len: usize, rate: usize) -> Self {
        Self {
            data: patterned(len),
            rate,
            turn: tokio::sync::Mutex::new(()),
            calls: AtomicUsize::new(0),
            running: Arc::default(),
            refuse: false,
            asleep: Duration::ZERO,
            patience: None,
            first_call: Default::default(),
        }
    }
}

struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl MediaSource for Link {
    fn max_parallel_reads(&self) -> usize {
        8
    }

    fn is_unreachable(&self) -> bool {
        false
    }

    fn network_changed(&self) {}

    fn reconnects(&self) -> (u64, std::time::Duration) {
        (0, std::time::Duration::ZERO)
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        self.patience
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        None
    }

    fn content_length(&self) -> u64 {
        self.data.len() as u64
    }

    fn content_type(&self) -> &str {
        "video/x-matroska"
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.running.fetch_add(1, Ordering::SeqCst);
        let running = Running(Arc::clone(&self.running));
        let awake = *self.first_call.get_or_init(tokio::time::Instant::now) + self.asleep;
        Box::pin(async move {
            let _running = running;
            tokio::time::sleep_until(awake).await;
            if self.refuse {
                return Err(ProtocolError::Unauthorized);
            }
            let start = (offset as usize).min(self.data.len());
            let end = (start + len).min(self.data.len());
            let _turn = self.turn.lock().await;
            tokio::time::sleep(Duration::from_secs_f64(
                (end - start) as f64 / self.rate as f64,
            ))
            .await;
            Ok(self.data.slice(start..end))
        })
    }
}

#[tokio::test(start_paused = true)]
async fn a_slow_link_that_keeps_delivering_is_waited_for() {
    // 3 MiB at 40 KiB/s takes far longer than the silence limit.
    let link = Arc::new(Link::new(3 * 1024 * 1024, 40 * 1024));
    let buffer = ReadAheadBuffer::new(link.clone(), ReadAheadConfig::default());
    let health = buffer.subscribe_health();
    let mut got = Vec::new();
    while got.len() < link.data.len() {
        let step = buffer.read_range(got.len() as u64, CHUNK).await.unwrap();
        got.extend_from_slice(&step);
    }
    assert_eq!(got, link.data);
    assert!(!health.has_changed().unwrap(), "reported as trouble");
    assert_eq!(buffer.stats().timeouts, 0);
}

#[tokio::test(start_paused = true)]
async fn seeking_about_returns_exactly_the_bytes_asked_for() {
    let link = Arc::new(Link::new(8 * 1024 * 1024 + 123, 4 * 1024 * 1024));
    let buffer = ReadAheadBuffer::new(link.clone(), ReadAheadConfig::default());
    let len = link.data.len();
    let mut at = 7usize;
    for step in 0..60 {
        // Jump every few reads; in between, read on.
        if step % 4 == 0 {
            at = (at * 7919 + 100_003) % len;
        }
        let want = 1 + (step * 70_001) % (3 * CHUNK);
        let got = buffer.read_range(at as u64, want).await.unwrap();
        let end = (at + want).min(len);
        assert_eq!(got, link.data.slice(at..end), "step {step}");
        at = end % len;
    }
}

#[tokio::test(start_paused = true)]
async fn the_window_opens_only_for_sequential_reading() {
    let link = Arc::new(Link::new(32 * 1024 * 1024, 2 * 1024 * 1024));
    let buffer = ReadAheadBuffer::new(link.clone(), ReadAheadConfig::default());
    for jump in 0..10 {
        buffer
            .read_range(jump * 8 * CHUNK as u64, 100)
            .await
            .unwrap();
    }
    assert_eq!(link.calls.load(Ordering::SeqCst), 10, "a seek read ahead");
    for step in 0..24 {
        let at = 90 * CHUNK as u64 + step * CHUNK as u64;
        buffer.read_range(at, CHUNK).await.unwrap();
    }
    let ahead = link.calls.load(Ordering::SeqCst) - 10 - 24;
    assert!((1..=16).contains(&ahead), "read {ahead} chunks ahead");
}

#[tokio::test(start_paused = true)]
async fn abandoned_readers_do_not_pile_up_requests() {
    let link = Arc::new(Link::new(64 * 1024 * 1024, 100 * 1024));
    let buffer = ReadAheadBuffer::new(link.clone(), ReadAheadConfig::default());
    for seek in 0..30u64 {
        let read = buffer.read_range(seek * 2 * 1024 * 1024, CHUNK);
        let _ = tokio::time::timeout(Duration::from_millis(100), read).await;
    }
    // Only what could be sent at once went out; the rest was never asked for.
    assert!(link.calls.load(Ordering::SeqCst) <= 8);
    buffer.close();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        link.running.load(Ordering::SeqCst),
        0,
        "a read outlived close"
    );
}

#[tokio::test(start_paused = true)]
async fn a_rejected_login_is_not_tried_again() {
    let mut link = Link::new(4 * CHUNK, 1024 * 1024);
    link.refuse = true;
    let link = Arc::new(link);
    let buffer = ReadAheadBuffer::new(link.clone(), ReadAheadConfig::default());
    let error = buffer.read_range(0, CHUNK).await.unwrap_err();
    assert!(matches!(error, ProtocolError::Unauthorized));
    assert_eq!(link.calls.load(Ordering::SeqCst), 1);
    assert!(matches!(buffer.health(), SourceHealth::Failed { .. }));
}

#[tokio::test(start_paused = true)]
async fn a_link_too_slow_for_a_whole_chunk_still_moves_forward() {
    // At 10 KiB/s a whole chunk takes longer than the silence limit, so the
    // requests have to get smaller.
    let link = Arc::new(Link::new(2 * CHUNK, 10 * 1024));
    let buffer = ReadAheadBuffer::new(link.clone(), ReadAheadConfig::default());
    let mut got = Vec::new();
    while got.len() < link.data.len() {
        let step = buffer.read_range(got.len() as u64, CHUNK).await.unwrap();
        got.extend_from_slice(&step);
    }
    assert_eq!(got, link.data);
    assert!(
        buffer.stats().timeouts >= 1,
        "the first request was too big"
    );
}

#[tokio::test(start_paused = true)]
async fn a_source_that_asks_for_patience_is_not_reported_as_trouble() {
    // A disk spinning up: nothing for longer than the buffer's own limit.
    let mut link = Link::new(CHUNK, 1024 * 1024);
    link.asleep = Duration::from_secs(20);
    link.patience = Some(Duration::from_secs(60));
    let link = Arc::new(link);
    let buffer = ReadAheadBuffer::new(link.clone(), ReadAheadConfig::default());
    let health = buffer.subscribe_health();
    let got = buffer.read_range(0, CHUNK).await.unwrap();
    assert_eq!(got, link.data);
    assert!(!health.has_changed().unwrap(), "reported as trouble");
    assert_eq!(buffer.stats().timeouts, 0);
}
