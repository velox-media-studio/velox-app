use bytes::Bytes;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use velox_protocol::source::BoxFuture;
use velox_protocol::{
    ErrorCategory, LocalFileSource, LocalRangeProxy, MediaSource, ProtocolError, ReadAheadBuffer,
    ReadAheadConfig, SourceHealth,
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn patterned(len: usize) -> Bytes {
    let mut data = vec![0u8; len];
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    for byte in &mut data {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *byte = (x >> 24) as u8;
    }
    Bytes::from(data)
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in data {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[derive(Debug, Clone, Copy)]
enum FailKind {
    Unreachable,
    Unauthorized,
    PermissionDenied,
    NotFound,
    Timeout,
    InvalidResponse,
    Interrupted,
    IoReset,
}

fn make_error(kind: FailKind) -> ProtocolError {
    match kind {
        FailKind::Unreachable => ProtocolError::Unreachable("connection failed".to_string()),
        FailKind::Unauthorized => ProtocolError::Unauthorized,
        FailKind::PermissionDenied => ProtocolError::PermissionDenied("denied".to_string()),
        FailKind::NotFound => ProtocolError::NotFound("missing".to_string()),
        FailKind::Timeout => ProtocolError::Timeout(Duration::from_secs(1)),
        FailKind::InvalidResponse => ProtocolError::InvalidResponse("bad response".to_string()),
        FailKind::Interrupted => ProtocolError::Interrupted("connection dropped".to_string()),
        FailKind::IoReset => ProtocolError::Io(io::Error::new(
            io::ErrorKind::ConnectionReset,
            "reset by peer",
        )),
    }
}

enum FailPlan {
    None,
    Sequence(VecDeque<FailKind>),
    Always(FailKind),
}

struct FakeState {
    calls: AtomicUsize,
    bytes_served: AtomicUsize,
    requests: Mutex<Vec<(u64, usize)>>,
    fail_plan: Mutex<FailPlan>,
    short_plan: Mutex<VecDeque<usize>>,
    delay_for: Mutex<HashMap<u64, Duration>>,
    delay_once: Mutex<HashMap<u64, Duration>>,
    started: Mutex<Vec<u64>>,
    cancelled: Mutex<Vec<u64>>,
    call_times: Mutex<Vec<tokio::time::Instant>>,
}

impl FakeState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            bytes_served: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
            fail_plan: Mutex::new(FailPlan::None),
            short_plan: Mutex::new(VecDeque::new()),
            delay_for: Mutex::new(HashMap::new()),
            delay_once: Mutex::new(HashMap::new()),
            started: Mutex::new(Vec::new()),
            cancelled: Mutex::new(Vec::new()),
            call_times: Mutex::new(Vec::new()),
        })
    }
}

struct CancelGuard {
    state: Arc<FakeState>,
    offset: u64,
    armed: bool,
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        if self.armed {
            lock(&self.state.cancelled).push(self.offset);
        }
    }
}

#[derive(Clone)]
struct FakeSource {
    data: Bytes,
    state: Arc<FakeState>,
}

impl FakeSource {
    fn new(data: Bytes) -> Self {
        Self {
            data,
            state: FakeState::new(),
        }
    }

    fn fail_sequence(&self, failures: impl IntoIterator<Item = FailKind>) {
        *lock(&self.state.fail_plan) = FailPlan::Sequence(failures.into_iter().collect());
    }

    fn fail_always(&self, failure: FailKind) {
        *lock(&self.state.fail_plan) = FailPlan::Always(failure);
    }
}

impl MediaSource for FakeSource {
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
        None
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
        let data = self.data.clone();
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            state.calls.fetch_add(1, Ordering::SeqCst);
            lock(&state.call_times).push(tokio::time::Instant::now());
            lock(&state.requests).push((offset, len));
            lock(&state.started).push(offset);
            let once_delay = lock(&state.delay_once).remove(&offset);
            let delay = lock(&state.delay_for).get(&offset).copied().or(once_delay);
            let mut cancel_guard = CancelGuard {
                state: Arc::clone(&state),
                offset,
                armed: true,
            };
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            let failure = {
                let mut plan = lock(&state.fail_plan);
                match &mut *plan {
                    FailPlan::None => None,
                    FailPlan::Sequence(queue) => queue.pop_front(),
                    FailPlan::Always(kind) => Some(*kind),
                }
            };
            if let Some(kind) = failure {
                cancel_guard.armed = false;
                return Err(make_error(kind));
            }
            let start = (offset as usize).min(data.len());
            let end = start.saturating_add(len).min(data.len());
            let mut slice_len = end - start;
            if let Some(limit) = lock(&state.short_plan).pop_front() {
                slice_len = slice_len.min(limit);
            }
            let slice = data.slice(start..start + slice_len);
            state.bytes_served.fetch_add(slice.len(), Ordering::SeqCst);
            cancel_guard.armed = false;
            Ok(slice)
        })
    }
}

async fn http_get(
    addr: SocketAddr,
    path: &str,
    range: Option<&str>,
) -> io::Result<(String, Vec<u8>)> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(range) = range {
        request.push_str(&format!("Range: {range}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => response.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    Ok(split_response(&response))
}

fn split_response(response: &[u8]) -> (String, Vec<u8>) {
    if let Some(pos) = response.windows(4).position(|window| window == b"\r\n\r\n") {
        (
            String::from_utf8_lossy(&response[..pos]).into_owned(),
            response[pos + 4..].to_vec(),
        )
    } else {
        (String::from_utf8_lossy(response).into_owned(), Vec::new())
    }
}

async fn wait_until(timeout_duration: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = std::time::Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= timeout_duration {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[test]
fn error_classification_matches_contract() {
    assert!(ProtocolError::Unreachable("x".into()).is_transient());
    assert!(ProtocolError::Timeout(Duration::from_secs(1)).is_transient());
    assert!(ProtocolError::Interrupted("x".into()).is_transient());
    for kind in [
        io::ErrorKind::ConnectionReset,
        io::ErrorKind::ConnectionRefused,
        io::ErrorKind::ConnectionAborted,
        io::ErrorKind::TimedOut,
        io::ErrorKind::UnexpectedEof,
        io::ErrorKind::NetworkUnreachable,
        io::ErrorKind::HostUnreachable,
        io::ErrorKind::NetworkDown,
        io::ErrorKind::NotConnected,
        io::ErrorKind::AddrNotAvailable,
        io::ErrorKind::WouldBlock,
        io::ErrorKind::Interrupted,
    ] {
        assert!(ProtocolError::Io(io::Error::new(kind, "transient")).is_transient());
    }
    assert!(!ProtocolError::Unauthorized.is_transient());
    assert!(!ProtocolError::PermissionDenied("x".into()).is_transient());
    assert!(!ProtocolError::NotFound("x".into()).is_transient());
    assert!(!ProtocolError::SourceChanged.is_transient());
    assert!(!ProtocolError::Unsupported("x".into()).is_transient());
    assert!(!ProtocolError::InvalidResponse("x".into()).is_transient());
    assert!(!ProtocolError::InvalidRange.is_transient());
    assert!(!ProtocolError::Io(io::Error::new(io::ErrorKind::InvalidData, "bad")).is_transient());
}

#[tokio::test(start_paused = true)]
async fn concurrent_same_chunk_downloads_once() {
    let payload = patterned(1024);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    lock(&state.delay_for).insert(0, Duration::from_millis(50));
    let config = ReadAheadConfig {
        chunk_size: 1024,
        prefetch_chunks: 0,
        max_cached_chunks: 4,
        max_cached_bytes: 4096,
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);

    let mut handles = Vec::new();
    for _ in 0..20 {
        let buffer = buffer.clone();
        let expected = payload.clone();
        handles.push(tokio::spawn(async move {
            let data = buffer.read_range(0, 1024).await.unwrap();
            assert_eq!(data, expected);
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }
    assert_eq!(state.calls.load(Ordering::SeqCst), 1);
    assert_eq!(state.bytes_served.load(Ordering::SeqCst), 1024);
}

#[tokio::test]
async fn sequential_64mb_downloads_at_most_file_plus_one_chunk() {
    let total = 64 * 1024 * 1024usize;
    let payload = Bytes::from(vec![0x5Au8; total]);
    let source = FakeSource::new(payload);
    let state = Arc::clone(&source.state);
    let config = ReadAheadConfig::default();
    let chunk_size = config.chunk_size;
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);

    let mut offset = 0usize;
    while offset < total {
        let want = (256 * 1024).min(total - offset);
        let data = buffer.read_range(offset as u64, want).await.unwrap();
        assert_eq!(data.len(), want);
        offset += want;
    }
    let downloaded = state.bytes_served.load(Ordering::SeqCst);
    assert!(
        downloaded <= total + chunk_size,
        "downloaded {downloaded} exceeds {}",
        total + chunk_size
    );
}

#[tokio::test]
async fn seek_keeps_sent_reads_and_new_position_is_fast() {
    let payload = patterned(16 * 1024);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    {
        let mut delays = lock(&state.delay_for);
        delays.insert(2048, Duration::from_secs(60));
    }
    let config = ReadAheadConfig {
        chunk_size: 1024,
        prefetch_chunks: 3,
        max_cached_chunks: 16,
        max_cached_bytes: 16 * 1024,
        // Longer than the waits below, so a read timeout cannot stand in
        // for cancellation.
        read_timeout: Duration::from_secs(120),
        retry_timeout: Duration::from_secs(120),
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);

    // Reading on from the first chunk is what starts the read-ahead.
    let first = buffer.read_range(0, 2048).await.unwrap();
    assert_eq!(first, payload.slice(0..2048));
    let started_old = tokio::time::timeout(
        Duration::from_secs(1),
        wait_until(Duration::from_secs(1), || {
            lock(&state.started).contains(&2048)
        }),
    )
    .await
    .unwrap();
    assert!(started_old, "old prefetch did not start");

    let started = std::time::Instant::now();
    let moved = tokio::time::timeout(Duration::from_secs(20), buffer.read_range(10 * 1024, 1024))
        .await
        .expect("new position waited for old prefetch")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(moved, payload.slice(10 * 1024..11 * 1024));
    tokio::time::sleep(Duration::from_millis(100)).await;
    // What was already asked for still arrives, so it is left to finish.
    assert!(!lock(&state.cancelled).contains(&2048));
    assert!(
        !lock(&state.started).contains(&3072),
        "the old position was asked for again"
    );
    buffer.close();
}

#[tokio::test]
async fn cache_respects_byte_cap_and_lru_order() {
    let payload = patterned(20 * 1024);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    let chunk_size = 4096usize;
    let limit = 3 * chunk_size;
    let config = ReadAheadConfig {
        chunk_size,
        prefetch_chunks: 0,
        max_cached_chunks: 100,
        max_cached_bytes: limit,
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);

    for idx in [0u64, 1, 2] {
        let data = buffer
            .read_range(idx * chunk_size as u64, chunk_size)
            .await
            .unwrap();
        assert_eq!(
            data,
            payload.slice(idx as usize * chunk_size..(idx as usize + 1) * chunk_size)
        );
        assert!(buffer.cached_bytes() <= limit);
    }
    assert_eq!(state.calls.load(Ordering::SeqCst), 3);
    assert_eq!(buffer.cached_bytes(), limit);

    let _ = buffer.read_range(0, chunk_size).await.unwrap();
    assert_eq!(state.calls.load(Ordering::SeqCst), 3);
    assert!(buffer.cached_bytes() <= limit);

    let _ = buffer
        .read_range(3 * chunk_size as u64, chunk_size)
        .await
        .unwrap();
    assert_eq!(state.calls.load(Ordering::SeqCst), 4);
    assert!(buffer.cached_bytes() <= limit);

    let _ = buffer
        .read_range(chunk_size as u64, chunk_size)
        .await
        .unwrap();
    assert_eq!(state.calls.load(Ordering::SeqCst), 5);
    assert!(buffer.cached_bytes() <= limit);

    let _ = buffer.read_range(0, chunk_size).await.unwrap();
    assert_eq!(state.calls.load(Ordering::SeqCst), 5);
    assert!(buffer.cached_bytes() <= limit);
}

#[tokio::test(start_paused = true)]
async fn short_read_resumes_from_breakpoint_without_redownloading_chunk() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    {
        let mut short = lock(&state.short_plan);
        short.push_back(1024);
        short.push_back(1024);
    }
    let config = ReadAheadConfig {
        chunk_size: 4096,
        prefetch_chunks: 0,
        max_cached_chunks: 2,
        max_cached_bytes: 8192,
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    let data = buffer.read_range(0, 4096).await.unwrap();
    assert_eq!(data, payload);
    let requests = lock(&state.requests).clone();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0], (0, 4096));
    assert_eq!(requests[1], (1024, 3072));
    assert_eq!(requests[2], (2048, 2048));
    assert_eq!(state.bytes_served.load(Ordering::SeqCst), 4096);
    assert_eq!(buffer.health(), SourceHealth::Healthy);
}

#[tokio::test]
async fn reconnect_three_times_then_hash_matches_through_proxy() {
    let payload = patterned(512 * 1024);
    let source = FakeSource::new(payload.clone());
    source.fail_sequence([
        FailKind::Interrupted,
        FailKind::IoReset,
        FailKind::Unreachable,
    ]);
    let state = Arc::clone(&source.state);
    let proxy = LocalRangeProxy::start().await.unwrap();
    let (token, url) = proxy
        .register_source(
            Arc::new(source),
            // One request for the whole file, so the call count is exact.
            ReadAheadConfig {
                chunk_size: 1024 * 1024,
                ..ReadAheadConfig::default()
            },
        )
        .await;
    let addr = proxy.addr();
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .unwrap()
        .to_string();
    let client = tokio::spawn(async move { http_get(addr, &path, None).await });
    let since = loop {
        if let Some(SourceHealth::Reconnecting { since, attempts }) = proxy.health(&token) {
            assert!(attempts >= 1);
            break since;
        }
        tokio::task::yield_now().await;
    };
    assert!(since <= tokio::time::Instant::now());
    tokio::time::pause();
    let (head, body) = client.await.unwrap().unwrap();
    assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
    assert!(head.contains("Content-Length: 524288"), "head: {head}");
    assert_eq!(body.len(), payload.len());
    assert_eq!(fnv1a(&body), fnv1a(&payload));
    assert_eq!(state.calls.load(Ordering::SeqCst), 4);
    assert_eq!(proxy.health(&token), Some(SourceHealth::Healthy));
}

#[tokio::test(start_paused = true)]
async fn retry_timeout_default_45s_virtual_clock() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload);
    source.fail_always(FailKind::Unreachable);
    let state = Arc::clone(&source.state);
    let buffer = ReadAheadBuffer::new(Arc::new(source), ReadAheadConfig::default());
    let start = tokio::time::Instant::now();
    let err = buffer.read_range(0, 4096).await.unwrap_err();
    let elapsed = start.elapsed();
    assert!(matches!(err, ProtocolError::Unreachable(_)));
    assert!(
        elapsed >= Duration::from_secs(44) && elapsed <= Duration::from_secs(47),
        "unexpected retry duration {elapsed:?}"
    );
    assert!(state.calls.load(Ordering::SeqCst) > 10);
    match buffer.health() {
        SourceHealth::Failed { category, message } => {
            assert_eq!(category, ErrorCategory::Unreachable);
            assert!(!message.is_empty());
        }
        other => panic!("unexpected health {other:?}"),
    }
}

#[tokio::test]
async fn retry_timeout_closes_proxy_connection_and_marks_failed() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload);
    source.fail_always(FailKind::Unreachable);
    let state = Arc::clone(&source.state);
    let config = ReadAheadConfig {
        retry_timeout: Duration::from_secs(2),
        ..ReadAheadConfig::default()
    };
    let proxy = LocalRangeProxy::start().await.unwrap();
    let (token, url) = proxy.register_source(Arc::new(source), config).await;
    let addr = proxy.addr();
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .unwrap()
        .to_string();
    let client = tokio::spawn(async move { http_get(addr, &path, None).await });
    loop {
        if matches!(
            proxy.health(&token),
            Some(SourceHealth::Reconnecting { .. })
        ) {
            break;
        }
        tokio::task::yield_now().await;
    }
    tokio::time::pause();
    let (head, body) = client.await.unwrap().unwrap();
    assert!(head.starts_with("HTTP/1.1 502 Bad Gateway"), "head: {head}");
    assert!(
        !head.contains("206") && !head.contains("200"),
        "head: {head}"
    );
    assert!(
        body.is_empty(),
        "failed response must not pad missing bytes"
    );
    match proxy.health(&token) {
        Some(SourceHealth::Failed { category, message }) => {
            assert_eq!(category, ErrorCategory::Unreachable);
            assert!(!message.is_empty());
        }
        other => panic!("unexpected health {other:?}"),
    }
    assert!(state.calls.load(Ordering::SeqCst) >= 2);
}

#[tokio::test(start_paused = true)]
async fn unauthorized_fails_immediately_without_retry() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload.clone());
    source.fail_always(FailKind::Unauthorized);
    let state = Arc::clone(&source.state);
    let buffer = ReadAheadBuffer::new(Arc::new(source), ReadAheadConfig::default());
    let start = tokio::time::Instant::now();
    let err = buffer.read_range(0, 4096).await.unwrap_err();
    assert!(matches!(err, ProtocolError::Unauthorized));
    assert!(start.elapsed() < Duration::from_millis(1));
    assert_eq!(state.calls.load(Ordering::SeqCst), 1);
    match buffer.health() {
        SourceHealth::Failed { category, .. } => {
            assert_eq!(category, ErrorCategory::Unauthorized);
        }
        other => panic!("unexpected health {other:?}"),
    }
}

#[tokio::test]
async fn unauthorized_closes_proxy_connection_without_retry() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload);
    source.fail_always(FailKind::Unauthorized);
    let state = Arc::clone(&source.state);
    let proxy = LocalRangeProxy::start().await.unwrap();
    let (token, url) = proxy
        .register_source(Arc::new(source), ReadAheadConfig::default())
        .await;
    let addr = proxy.addr();
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .unwrap()
        .to_string();
    let (head, body) = http_get(addr, &path, None).await.unwrap();
    assert!(head.starts_with("HTTP/1.1 403 Forbidden"), "head: {head}");
    assert!(
        !head.contains("206") && !head.contains("200"),
        "head: {head}"
    );
    assert!(body.is_empty());
    assert_eq!(state.calls.load(Ordering::SeqCst), 1);
    match proxy.health(&token) {
        Some(SourceHealth::Failed { category, .. }) => {
            assert_eq!(category, ErrorCategory::Unauthorized);
        }
        other => panic!("unexpected health {other:?}"),
    }
}

#[tokio::test]
async fn retry_now_skips_backoff_wait() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload.clone());
    // The backoff doubles from 500 ms, so the fourth wait is 4 s: long enough
    // to tell a skipped wait from a slow machine.
    source.fail_sequence([FailKind::Unreachable; 4]);
    let state = Arc::clone(&source.state);
    let proxy = LocalRangeProxy::start().await.unwrap();
    let (token, url) = proxy
        .register_source(Arc::new(source), ReadAheadConfig::default())
        .await;
    let addr = proxy.addr();
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .unwrap()
        .to_string();
    let client = tokio::spawn(async move { http_get(addr, &path, None).await });
    let since = loop {
        if let Some(SourceHealth::Reconnecting { since, attempts }) = proxy.health(&token) {
            if attempts == 4 {
                break since;
            }
        }
        tokio::task::yield_now().await;
    };
    assert!(since <= tokio::time::Instant::now());
    assert!(proxy.retry_now(&token));
    let (head, body) = client.await.unwrap().unwrap();
    assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
    assert_eq!(body, payload);
    assert_eq!(state.calls.load(Ordering::SeqCst), 5);
    let call_times = lock(&state.call_times).clone();
    assert_eq!(call_times.len(), 5);
    let spacing = call_times[4].duration_since(call_times[3]);
    assert!(spacing < Duration::from_secs(2), "spacing {spacing:?}");
    assert_eq!(proxy.health(&token), Some(SourceHealth::Healthy));
}

#[tokio::test]
async fn unregister_closes_connection_and_cancels_download_promptly() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    lock(&state.delay_for).insert(0, Duration::from_secs(60));
    let config = ReadAheadConfig {
        chunk_size: 4096,
        prefetch_chunks: 0,
        ..ReadAheadConfig::default()
    };
    let proxy = LocalRangeProxy::start().await.unwrap();
    let (token, url) = proxy.register_source(Arc::new(source), config).await;
    let addr = proxy.addr();
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .unwrap()
        .to_string();
    let client = tokio::spawn(async move { http_get(addr, &path, None).await });
    let started = wait_until(Duration::from_secs(1), || lock(&state.started).contains(&0)).await;
    assert!(started, "source read did not start");

    let started = std::time::Instant::now();
    proxy.unregister_source(&token).await;
    let (head, body) = tokio::time::timeout(Duration::from_secs(20), client)
        .await
        .expect("connection did not close")
        .unwrap()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        head.is_empty(),
        "head should not be sent before first data: {head}"
    );
    assert!(body.len() < payload.len());
    let cancelled = wait_until(Duration::from_secs(1), || {
        lock(&state.cancelled).contains(&0)
    })
    .await;
    assert!(cancelled, "download was not cancelled");
    assert!(!proxy.retry_now(&token));
}

#[tokio::test]
async fn client_disconnect_keeps_the_read_already_sent() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    lock(&state.delay_for).insert(0, Duration::from_millis(500));
    let config = ReadAheadConfig {
        chunk_size: 4096,
        prefetch_chunks: 0,
        ..ReadAheadConfig::default()
    };
    let proxy = LocalRangeProxy::start().await.unwrap();
    let (_token, url) = proxy.register_source(Arc::new(source), config).await;
    let addr = proxy.addr();
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .unwrap()
        .to_string();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let started = wait_until(Duration::from_secs(1), || lock(&state.started).contains(&0)).await;
    assert!(started, "source read did not start");
    drop(stream);
    // The data is on its way, so the read finishes and fills the cache.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!lock(&state.cancelled).contains(&0));
    assert_eq!(state.calls.load(Ordering::SeqCst), 1);
    proxy.unregister_source(&_token).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curl_segmented_download_matches_hash_and_legacy_url_works() {
    let payload = patterned(1024 * 1024);
    let source = Arc::new(FakeSource::new(payload.clone()));
    let config = ReadAheadConfig {
        chunk_size: 64 * 1024,
        prefetch_chunks: 2,
        ..ReadAheadConfig::default()
    };
    let proxy = LocalRangeProxy::start().await.unwrap();
    assert_eq!(proxy.addr().ip(), Ipv4Addr::LOCALHOST);
    let (token, url) = proxy
        .register_source_with_filename(
            Arc::clone(&source) as Arc<dyn MediaSource>,
            config,
            "My Episode (1) [1080p].mkv",
        )
        .await;
    assert!(url.starts_with(&format!("http://{}/stream/{}/", proxy.addr(), token)));
    assert!(
        url.contains("My%20Episode%20%281%29%20%5B1080p%5D.mkv"),
        "url: {url}"
    );

    let len = payload.len();
    let segments = 4usize;
    let segment_len = len / segments;
    let url_for_curl = url.clone();
    let parts = tokio::task::spawn_blocking(move || -> Result<Vec<Vec<u8>>, String> {
        let mut parts = Vec::new();
        for i in 0..segments {
            let start = i * segment_len;
            let end = if i + 1 == segments {
                len - 1
            } else {
                (i + 1) * segment_len - 1
            };
            let range = format!("{start}-{end}");
            let output = std::process::Command::new("curl")
                .args(["-fsS", "--noproxy", "*", "-r", &range, &url_for_curl])
                .output()
                .map_err(|err| format!("failed to run curl: {err}"))?;
            if !output.status.success() {
                return Err(format!(
                    "curl failed for {range}: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
            parts.push(output.stdout);
        }
        Ok(parts)
    })
    .await
    .unwrap()
    .unwrap();
    let mut assembled = Vec::with_capacity(len);
    for part in parts {
        assembled.extend_from_slice(&part);
    }
    assert_eq!(assembled.len(), payload.len());
    assert_eq!(fnv1a(&assembled), fnv1a(&payload));
    assert_eq!(assembled.as_slice(), payload.as_ref());

    let legacy_path = format!("/stream/{token}");
    let (head, body) = http_get(proxy.addr(), &legacy_path, Some("bytes=100-199"))
        .await
        .unwrap();
    assert!(
        head.starts_with("HTTP/1.1 206 Partial Content"),
        "head: {head}"
    );
    assert!(
        head.contains("Content-Range: bytes 100-199/1048576"),
        "head: {head}"
    );
    assert_eq!(body, payload.slice(100..200));
}

#[tokio::test]
async fn oversized_request_headers_are_rejected() {
    let proxy = LocalRangeProxy::start().await.unwrap();
    let stream = TcpStream::connect(proxy.addr()).await.unwrap();
    let mut request = b"GET /stream/missing HTTP/1.1\r\nHost: localhost\r\nX-Pad: ".to_vec();
    request.extend(std::iter::repeat_n(b'a', 20 * 1024));
    request.extend_from_slice(b"\r\n\r\n");
    let (mut reader, mut writer) = stream.into_split();
    let write_task = tokio::spawn(async move {
        let _ = writer.write_all(&request).await;
    });
    let mut response = Vec::new();
    let mut buf = [0u8; 1024];
    let finished = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match reader.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => response.extend_from_slice(&buf[..n]),
            }
        }
    })
    .await;
    assert!(finished.is_ok(), "oversized headers were not rejected");
    let _ = write_task.await;
    let head = String::from_utf8_lossy(&response);
    assert!(
        head.is_empty() || head.starts_with("HTTP/1.1 431"),
        "unexpected response: {head}"
    );
}

#[tokio::test(start_paused = true)]
async fn slow_request_headers_timeout() {
    let proxy = LocalRangeProxy::start().await.unwrap();
    let mut stream = TcpStream::connect(proxy.addr()).await.unwrap();
    stream
        .write_all(b"GET /stream/x HTTP/1.1\r\nHost: localhost\r\n")
        .await
        .unwrap();
    let start = tokio::time::Instant::now();
    let mut buf = [0u8; 64];
    let _ = stream.read(&mut buf).await;
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_secs(9) && elapsed <= Duration::from_secs(11),
        "unexpected header timeout {elapsed:?}"
    );
}

#[tokio::test]
async fn local_file_keeps_handle_and_reads_concurrently() {
    let payload = patterned(256 * 1024);
    let path =
        std::env::temp_dir().join(format!("velox-protocol-test-{}.mkv", uuid::Uuid::new_v4()));
    std::fs::write(&path, &payload).unwrap();
    let local = Arc::new(LocalFileSource::open(&path).await.unwrap());
    assert_eq!(local.content_length(), payload.len() as u64);
    assert_eq!(local.content_type(), "video/x-matroska");
    #[cfg(unix)]
    {
        std::fs::remove_file(&path).unwrap();
    }

    let mut handles = Vec::new();
    for i in 0..16usize {
        let source = Arc::clone(&local);
        let expected = payload.clone();
        let offset = i * 4096;
        handles.push(tokio::spawn(async move {
            let data = source.read_at(offset as u64, 4096).await.unwrap();
            assert_eq!(data, expected.slice(offset..offset + 4096));
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }

    let buffered = ReadAheadBuffer::new(
        Arc::clone(&local) as Arc<dyn MediaSource>,
        ReadAheadConfig::passthrough(),
    );
    let read = buffered.read_range(1234, 500).await.unwrap();
    assert_eq!(read, payload.slice(1234..1734));

    #[cfg(not(unix))]
    {
        let _ = std::fs::remove_file(&path);
    }
}

#[tokio::test(start_paused = true)]
async fn prefetch_hang_times_out_and_foreground_reader_retries() {
    let payload = patterned(3072);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    lock(&state.delay_once).insert(2048, Duration::from_secs(3600));
    let config = ReadAheadConfig {
        chunk_size: 1024,
        prefetch_chunks: 1,
        max_cached_chunks: 8,
        max_cached_bytes: 8192,
        read_timeout: Duration::from_millis(100),
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    let states = Arc::new(Mutex::new(Vec::new()));
    let mut health_rx = buffer.subscribe_health();
    let watcher_states = Arc::clone(&states);
    let watcher = tokio::spawn(async move {
        while health_rx.changed().await.is_ok() {
            lock(&watcher_states).push(health_rx.borrow().clone());
        }
    });

    // Reading on from the first chunk is what starts the read-ahead.
    let first = buffer.read_range(0, 2048).await.unwrap();
    assert_eq!(first, payload.slice(0..2048));
    loop {
        if lock(&state.started).contains(&2048) {
            break;
        }
        tokio::task::yield_now().await;
    }
    let start = tokio::time::Instant::now();
    let got = buffer.read_range(2048, 1024).await.unwrap();
    let elapsed = start.elapsed();
    assert_eq!(got, payload.slice(2048..3072));
    assert!(elapsed >= Duration::from_millis(100), "elapsed {elapsed:?}");
    assert_eq!(buffer.health(), SourceHealth::Healthy);
    tokio::task::yield_now().await;
    watcher.abort();
    let states = lock(&states).clone();
    let reconnect = states
        .iter()
        .position(|state| matches!(state, SourceHealth::Reconnecting { .. }))
        .expect("missing Reconnecting state");
    let healthy = states[reconnect..]
        .iter()
        .position(|state| matches!(state, SourceHealth::Healthy))
        .expect("missing Healthy after Reconnecting");
    assert!(healthy > 0);
    assert!(lock(&state.requests)
        .iter()
        .any(|(offset, _)| *offset == 2048));
    let calls = lock(&state.requests)
        .iter()
        .filter(|(offset, _)| *offset == 2048)
        .count();
    assert_eq!(calls, 2);
}

#[tokio::test(start_paused = true)]
async fn retry_now_interrupts_hanging_read_immediately() {
    let payload = patterned(1024);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    lock(&state.delay_once).insert(0, Duration::from_secs(3600));
    let config = ReadAheadConfig {
        chunk_size: 1024,
        prefetch_chunks: 0,
        read_timeout: Duration::from_secs(5),
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    let start = tokio::time::Instant::now();
    let reader = {
        let buffer = buffer.clone();
        tokio::spawn(async move { buffer.read_range(0, 1024).await })
    };
    loop {
        if lock(&state.started).contains(&0) {
            break;
        }
        tokio::task::yield_now().await;
    }
    buffer.retry_now();
    let data = reader.await.unwrap().unwrap();
    let elapsed = start.elapsed();
    assert_eq!(data, payload);
    assert!(elapsed < Duration::from_millis(100), "elapsed {elapsed:?}");
    assert_eq!(state.calls.load(Ordering::SeqCst), 2);
    assert_eq!(buffer.health(), SourceHealth::Healthy);
}

#[tokio::test(start_paused = true)]
async fn hanging_read_times_out_and_fails_around_45s() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload);
    let state = Arc::clone(&source.state);
    lock(&state.delay_for).insert(0, Duration::from_secs(3600));
    let config = ReadAheadConfig {
        chunk_size: 4096,
        prefetch_chunks: 0,
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    let start = tokio::time::Instant::now();
    let err = buffer.read_range(0, 4096).await.unwrap_err();
    let elapsed = start.elapsed();
    assert!(matches!(err, ProtocolError::Timeout(_)));
    assert!(
        elapsed >= Duration::from_secs(44) && elapsed <= Duration::from_secs(47),
        "elapsed {elapsed:?}"
    );
    assert!(state.calls.load(Ordering::SeqCst) >= 2);
    match buffer.health() {
        SourceHealth::Failed { category, message } => {
            assert_eq!(category, ErrorCategory::Timeout);
            assert!(!message.is_empty());
        }
        other => panic!("unexpected health {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn timeout_drops_requests_to_256kb_then_recovers() {
    let chunk_size = 1024 * 1024usize;
    let payload = Bytes::from(vec![0x7Bu8; chunk_size * 3]);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    lock(&state.delay_once).insert(0, Duration::from_secs(3600));
    let config = ReadAheadConfig {
        chunk_size,
        prefetch_chunks: 0,
        max_cached_chunks: 100,
        max_cached_bytes: chunk_size * 8,
        read_timeout: Duration::from_millis(100),
        retry_timeout: Duration::from_secs(10),
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    for idx in 0..3u64 {
        let data = buffer
            .read_range(idx * chunk_size as u64, chunk_size)
            .await
            .unwrap();
        assert_eq!(data.len(), chunk_size);
    }
    let requests = lock(&state.requests).clone();
    assert_eq!(requests[0].1, chunk_size);
    assert!(
        requests[1].1 <= 256 * 1024,
        "after timeout request was {} bytes",
        requests[1].1
    );
    assert!(
        requests.iter().any(|(_, len)| *len > 256 * 1024),
        "request size never recovered"
    );
    assert_eq!(requests.last().unwrap().1, chunk_size);
}

#[tokio::test(start_paused = true)]
async fn short_reads_64kb_complete_1mb_without_advancing_time() {
    let payload = patterned(1024 * 1024);
    let source = FakeSource::new(payload.clone());
    let state = Arc::clone(&source.state);
    for _ in 0..16 {
        lock(&state.short_plan).push_back(64 * 1024);
    }
    let config = ReadAheadConfig {
        chunk_size: 1024 * 1024,
        prefetch_chunks: 0,
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    let start = tokio::time::Instant::now();
    let data = buffer.read_range(0, 1024 * 1024).await.unwrap();
    let elapsed = start.elapsed();
    assert_eq!(data, payload);
    assert_eq!(elapsed, Duration::ZERO);
    assert_eq!(state.calls.load(Ordering::SeqCst), 16);
    assert_eq!(state.bytes_served.load(Ordering::SeqCst), 1024 * 1024);
    assert_eq!(buffer.health(), SourceHealth::Healthy);
}

struct ProgressThenErrorSource {
    data: Bytes,
    calls: AtomicUsize,
}

impl MediaSource for ProgressThenErrorSource {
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
        None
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
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let data = self.data.clone();
        let offset = offset as usize;
        let len = len.min(64 * 1024);
        Box::pin(async move {
            if call.is_multiple_of(2) {
                return Err(ProtocolError::Interrupted(
                    "segment connection closed".to_string(),
                ));
            }
            let start = offset.min(data.len());
            let end = start.saturating_add(len).min(data.len());
            Ok(data.slice(start..end))
        })
    }
}

#[tokio::test(start_paused = true)]
async fn progress_each_segment_survives_past_retry_timeout() {
    let total = 6 * 1024 * 1024usize;
    let payload = Bytes::from(vec![0x33u8; total]);
    let source = ProgressThenErrorSource {
        data: payload.clone(),
        calls: AtomicUsize::new(0),
    };
    let config = ReadAheadConfig {
        chunk_size: 8 * 1024 * 1024,
        prefetch_chunks: 0,
        max_cached_chunks: 4,
        max_cached_bytes: 16 * 1024 * 1024,
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    let start = tokio::time::Instant::now();
    let data = buffer.read_range(0, total).await.unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed > Duration::from_secs(45), "elapsed {elapsed:?}");
    assert_eq!(data.len(), total);
    assert_eq!(fnv1a(&data), fnv1a(&payload));
    assert_eq!(buffer.health(), SourceHealth::Healthy);
}

#[tokio::test]
async fn first_data_errors_return_mapped_status_codes_without_partial_headers() {
    let cases = [
        (FailKind::Unauthorized, "HTTP/1.1 403 Forbidden"),
        (FailKind::PermissionDenied, "HTTP/1.1 403 Forbidden"),
        (FailKind::NotFound, "HTTP/1.1 404 Not Found"),
        (FailKind::Timeout, "HTTP/1.1 504 Gateway Timeout"),
        (FailKind::InvalidResponse, "HTTP/1.1 502 Bad Gateway"),
    ];
    for (kind, expected) in cases {
        let payload = patterned(4096);
        let source = FakeSource::new(payload);
        source.fail_always(kind);
        let config = ReadAheadConfig {
            retry_timeout: Duration::from_millis(50),
            ..ReadAheadConfig::default()
        };
        let proxy = LocalRangeProxy::start().await.unwrap();
        let (_token, url) = proxy.register_source(Arc::new(source), config).await;
        let addr = proxy.addr();
        let path = url
            .strip_prefix(&format!("http://{addr}"))
            .unwrap()
            .to_string();
        let (head, body) = http_get(addr, &path, None).await.unwrap();
        assert!(
            head.starts_with(expected),
            "expected {expected}, got: {head}"
        );
        assert!(
            !head.contains("206") && !head.contains("200"),
            "head: {head}"
        );
        assert!(body.is_empty());
    }
}

#[tokio::test]
async fn head_request_skips_source_read() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload);
    source.fail_always(FailKind::Unauthorized);
    let state = Arc::clone(&source.state);
    let proxy = LocalRangeProxy::start().await.unwrap();
    let (_token, url) = proxy
        .register_source(Arc::new(source), ReadAheadConfig::default())
        .await;
    let addr = proxy.addr();
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .unwrap()
        .to_string();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!("HEAD {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let (head, body) = split_response(&response);
    assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
    assert!(body.is_empty());
    assert_eq!(state.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn sequential_64_chunks_notifies_healthy_subscriber_zero_times() {
    let chunk_size = 64 * 1024usize;
    let total = 64 * chunk_size;
    let payload = Bytes::from(vec![0x4Du8; total]);
    let source = FakeSource::new(payload);
    let config = ReadAheadConfig {
        chunk_size,
        prefetch_chunks: 2,
        max_cached_chunks: 64,
        max_cached_bytes: 4 * 1024 * 1024,
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    let health_rx = buffer.subscribe_health();
    for idx in 0..64u64 {
        let data = buffer
            .read_range(idx * chunk_size as u64, chunk_size)
            .await
            .unwrap();
        assert_eq!(data.len(), chunk_size);
    }
    assert!(!health_rx.has_changed().unwrap_or(true));
    assert_eq!(buffer.health(), SourceHealth::Healthy);
}

#[tokio::test]
async fn passthrough_failure_updates_health_and_success_recovers() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload.clone());
    source.fail_sequence([FailKind::Unauthorized]);
    let buffer = ReadAheadBuffer::new(Arc::new(source), ReadAheadConfig::passthrough());
    let err = buffer.read_range(0, 1024).await.unwrap_err();
    assert!(matches!(err, ProtocolError::Unauthorized));
    match buffer.health() {
        SourceHealth::Failed { category, .. } => {
            assert_eq!(category, ErrorCategory::Unauthorized);
        }
        other => panic!("unexpected health {other:?}"),
    }
    let data = buffer.read_range(0, 1024).await.unwrap();
    assert_eq!(data, payload.slice(0..1024));
    assert_eq!(buffer.health(), SourceHealth::Healthy);
}

#[tokio::test]
async fn m4a_local_file_reports_audio_mp4() {
    let path =
        std::env::temp_dir().join(format!("velox-protocol-test-{}.m4a", uuid::Uuid::new_v4()));
    std::fs::write(&path, b"fake-m4a").unwrap();
    let source = LocalFileSource::open(&path).await.unwrap();
    assert_eq!(source.content_type(), "audio/mp4");
    let _ = std::fs::remove_file(&path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn benchmark_512mb_through_proxy() {
    let total = 512 * 1024 * 1024usize;
    let payload = Bytes::from(vec![0u8; total]);
    let source = FakeSource::new(payload);
    let proxy = LocalRangeProxy::start().await.unwrap();
    let (token, url) = proxy
        .register_source(Arc::new(source), ReadAheadConfig::default())
        .await;
    let addr = proxy.addr();
    let path = url
        .strip_prefix(&format!("http://{addr}"))
        .unwrap()
        .to_string();
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();

    let header_end = b"\r\n\r\n";
    let mut buffer = vec![0u8; 128 * 1024];
    let mut header_buf = Vec::new();
    let mut body_len = 0usize;
    let mut header_done = false;
    let start = std::time::Instant::now();
    loop {
        let n = stream.read(&mut buffer).await.unwrap();
        if n == 0 {
            break;
        }
        if header_done {
            body_len += n;
        } else {
            header_buf.extend_from_slice(&buffer[..n]);
            if let Some(pos) = header_buf
                .windows(header_end.len())
                .position(|window| window == header_end)
            {
                header_done = true;
                body_len += header_buf.len() - (pos + header_end.len());
                header_buf.clear();
            }
        }
    }
    let elapsed = start.elapsed();
    assert!(header_done, "no response headers");
    assert_eq!(body_len, total);
    let seconds = elapsed.as_secs_f64();
    let mib_per_second = (total as f64 / (1024.0 * 1024.0)) / seconds;
    println!(
        "512 MiB through proxy in {:.3}s: {:.1} MiB/s ({:.1} MB/s), token {}",
        seconds,
        mib_per_second,
        mib_per_second * 1.048576,
        token
    );
    proxy.unregister_source(&token).await;
}

#[tokio::test(start_paused = true)]
async fn retry_now_resets_retry_budget_window() {
    let payload = patterned(4096);
    let source = FakeSource::new(payload.clone());
    source.fail_always(FailKind::Unreachable);
    let state = Arc::clone(&source.state);
    let config = ReadAheadConfig {
        chunk_size: 4096,
        prefetch_chunks: 0,
        retry_timeout: Duration::from_secs(2),
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    let reader = {
        let buffer = buffer.clone();
        tokio::spawn(async move { buffer.read_range(0, 4096).await })
    };
    while state.calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_millis(1_500)).await;
    buffer.retry_now();
    tokio::time::advance(Duration::from_millis(1_000)).await;
    tokio::task::yield_now().await;
    assert!(
        !reader.is_finished(),
        "retry_now should have started a fresh retry window instead of failing at the original deadline"
    );
    *lock(&state.fail_plan) = FailPlan::None;
    buffer.retry_now();
    let data = tokio::time::timeout(Duration::from_secs(1), reader)
        .await
        .expect("read did not finish")
        .unwrap()
        .unwrap();
    assert_eq!(data, payload);
    assert_eq!(buffer.health(), SourceHealth::Healthy);
}

#[tokio::test(start_paused = true)]
async fn abandoning_a_new_attempt_does_not_clear_a_failure() {
    let payload = patterned(8192);
    let source = FakeSource::new(payload);
    source.fail_always(FailKind::Unreachable);
    let state = Arc::clone(&source.state);
    let config = ReadAheadConfig {
        chunk_size: 4096,
        prefetch_chunks: 0,
        retry_timeout: Duration::from_secs(2),
        ..ReadAheadConfig::default()
    };
    let buffer = ReadAheadBuffer::new(Arc::new(source), config);
    buffer.read_range(0, 4096).await.unwrap_err();
    assert!(matches!(buffer.health(), SourceHealth::Failed { .. }));

    // A second read starts retrying and its caller gives up on it, as a
    // player does when it closes its connection. Nothing was read meanwhile.
    let before = state.calls.load(Ordering::SeqCst);
    tokio::time::timeout(Duration::from_millis(100), buffer.read_range(4096, 4096))
        .await
        .unwrap_err();
    assert!(state.calls.load(Ordering::SeqCst) > before);
    tokio::task::yield_now().await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    match buffer.health() {
        SourceHealth::Failed { category, .. } => assert_eq!(category, ErrorCategory::Unreachable),
        other => panic!("unexpected health {other:?}"),
    }
}
