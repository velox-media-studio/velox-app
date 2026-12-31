use crate::buffer::{ReadAheadBuffer, ReadAheadConfig, ReadStats, SourceHealth};
use crate::error::ProtocolError;
use crate::lock;
use crate::source::MediaSource;
use bytes::Bytes;
use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const ACCEPT_ERROR_RETRY_DELAY: Duration = Duration::from_millis(10);
const ACCEPT_ERROR_REBIND_AFTER: u32 = 3;

#[derive(Debug, Error)]
pub enum ProxyError {
    /// Binding or probing the local listener failed.
    #[error("bind failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Result of [`LocalRangeProxy::ensure_alive`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyAddrStatus {
    /// The existing listener is reachable.
    Unchanged,
    /// The listener was broken and was rebuilt on the same address.
    Restarted,
    /// The original port could not be reclaimed and the proxy is now listening
    /// on a new address.
    Rebound(SocketAddr),
}

/// One consistent snapshot of what the proxy knows about a registered source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceEnd {
    /// Whether the source is healthy at this moment.
    pub healthy: bool,
    /// Whether the last byte of the file was handed to the player in the most
    /// recently started read request.
    pub delivered_to_end: bool,
}

#[derive(Debug, Clone, Copy)]
struct LastRequest {
    total: u64,
    delivered_to_end: bool,
}

#[derive(Debug, Default)]
struct Delivery {
    current: Option<LastRequest>,
}

impl Delivery {
    fn begin(&mut self, _start: u64, _end: u64, total: u64) {
        self.current = Some(LastRequest {
            total,
            delivered_to_end: false,
        });
    }

    fn hand_over(&mut self, through: u64) {
        if let Some(request) = &mut self.current {
            if request.total > 0 && through >= request.total {
                request.delivered_to_end = true;
            }
        }
    }

    fn delivered_to_end(&self) -> bool {
        self.current.is_some_and(|request| request.delivered_to_end)
    }
}

struct SourceEntry {
    buffer: Arc<ReadAheadBuffer>,
    /// The single health subscription of this registration, released with it.
    health_rx: watch::Receiver<SourceHealth>,
    delivery: std::sync::Mutex<Delivery>,
    cancel: CancellationToken,
    filename: Option<String>,
    /// The listener generation when the URL was last handed out.
    url_generation: AtomicU64,
}

enum ListenerCommand {
    Start(TcpListener),
    Pause(oneshot::Sender<()>),
}

struct ProxyInner {
    addr: std::sync::Mutex<SocketAddr>,
    registry: std::sync::Mutex<HashMap<String, Arc<SourceEntry>>>,
    ensure_lock: tokio::sync::Mutex<()>,
    /// Counts the listeners given up as broken. A system that takes the
    /// listener away takes the open connections with it.
    generation: AtomicU64,
    shutdown: CancellationToken,
    listener_tx: mpsc::UnboundedSender<ListenerCommand>,
    /// Cancelled and replaced to cut every open connection.
    #[cfg(feature = "test-hooks")]
    cut: std::sync::Mutex<CancellationToken>,
    #[cfg(test)]
    wakeups: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    injected_accept_errors: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    accept_errors_handled: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    injected_bind_errors: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    force_probe_failure: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl ProxyInner {
    fn take_injected_accept_error(&self) -> bool {
        self.injected_accept_errors
            .try_update(
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
                |value| value.checked_sub(1),
            )
            .is_ok()
    }

    fn take_injected_bind_error(&self) -> bool {
        self.injected_bind_errors
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
                value.checked_sub(1)
            })
            .is_ok()
    }
}

/// In-process HTTP/1.1 Range server bound exclusively to `127.0.0.1:<port>`.
///
/// Exposes registered [`MediaSource`]s at
/// `http://127.0.0.1:<port>/stream/<token>/<percent-encoded-filename>` and, for
/// backwards compatibility, `http://127.0.0.1:<port>/stream/<token>`.
pub struct LocalRangeProxy {
    inner: Arc<ProxyInner>,
}

impl LocalRangeProxy {
    /// Binds an ephemeral loopback port and starts the accept loop.
    pub async fn start() -> Result<Self, ProxyError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let (listener_tx, listener_rx) = mpsc::unbounded_channel();
        let inner = Arc::new(ProxyInner {
            addr: std::sync::Mutex::new(addr),
            registry: std::sync::Mutex::new(HashMap::new()),
            ensure_lock: tokio::sync::Mutex::new(()),
            generation: AtomicU64::new(0),
            shutdown: CancellationToken::new(),
            listener_tx,
            #[cfg(feature = "test-hooks")]
            cut: std::sync::Mutex::new(CancellationToken::new()),
            #[cfg(test)]
            wakeups: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            injected_accept_errors: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            accept_errors_handled: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            injected_bind_errors: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            force_probe_failure: std::sync::atomic::AtomicBool::new(false),
        });
        tokio::spawn(run_accept_loop(Arc::clone(&inner), listener, listener_rx));
        Ok(Self { inner })
    }

    /// Current loopback address of the proxy.
    pub fn addr(&self) -> SocketAddr {
        *lock(&self.inner.addr)
    }

    /// Registers a source and returns its local playable URL using the legacy
    /// `/stream/<token>` path.
    pub async fn register_source(
        &self,
        source: Arc<dyn MediaSource>,
        buffer_cfg: ReadAheadConfig,
    ) -> (String, String) {
        self.register_internal(source, buffer_cfg, None).await
    }

    /// Registers a source with a display filename and returns its local
    /// playable URL as `/stream/<token>/<percent-encoded-filename>`.
    pub async fn register_source_with_filename(
        &self,
        source: Arc<dyn MediaSource>,
        buffer_cfg: ReadAheadConfig,
        filename: &str,
    ) -> (String, String) {
        self.register_internal(source, buffer_cfg, Some(filename))
            .await
    }

    async fn register_internal(
        &self,
        source: Arc<dyn MediaSource>,
        buffer_cfg: ReadAheadConfig,
        filename: Option<&str>,
    ) -> (String, String) {
        let token = Uuid::new_v4().simple().to_string();
        let buffered = Arc::new(ReadAheadBuffer::new(source, buffer_cfg));
        let health_rx = buffered.subscribe_health();
        let cancel = self.inner.shutdown.child_token();
        let entry = Arc::new(SourceEntry {
            buffer: buffered,
            health_rx,
            delivery: std::sync::Mutex::new(Delivery::default()),
            cancel,
            filename: filename.map(str::to_string),
            url_generation: AtomicU64::new(self.inner.generation.load(Ordering::SeqCst)),
        });
        lock(&self.inner.registry).insert(token.clone(), entry);
        let base = format!("http://{}/stream/{}", self.addr(), token);
        let url = match filename {
            Some(name) if !name.is_empty() => {
                format!("{base}/{}", percent_encode_segment(name))
            }
            _ => base,
        };
        (token, url)
    }

    /// Removes a source and stops its cached downloads and active connections.
    pub async fn unregister_source(&self, token: &str) {
        let entry = lock(&self.inner.registry).remove(token);
        if let Some(entry) = entry {
            entry.cancel.cancel();
            entry.buffer.close();
        }
    }

    /// Checks whether the current listener is reachable. If not, rebinds on the
    /// original port (keeping existing URLs valid) or, if that port is no
    /// longer available, binds a new ephemeral port and reports it. Either way
    /// the connections made before are to be taken for dead, see
    /// [`Self::url_is_stale`].
    pub async fn ensure_alive(&self) -> Result<ProxyAddrStatus, ProxyError> {
        let _guard = self.inner.ensure_lock.lock().await;
        let current = self.addr();
        #[cfg(test)]
        let probe_ok = if self
            .inner
            .force_probe_failure
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            false
        } else {
            probe_proxy_listener(current).await
        };
        #[cfg(not(test))]
        let probe_ok = probe_proxy_listener(current).await;
        if probe_ok {
            return Ok(ProxyAddrStatus::Unchanged);
        }
        if self.inner.shutdown.is_cancelled() {
            return Err(ProxyError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "proxy has been shut down",
            )));
        }
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        self.release_listener().await?;
        match TcpListener::bind(current).await {
            Ok(listener) => {
                self.send_listener(listener)?;
                Ok(ProxyAddrStatus::Restarted)
            }
            Err(_) => {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
                let new_addr = listener.local_addr()?;
                *lock(&self.inner.addr) = new_addr;
                self.send_listener(listener)?;
                Ok(ProxyAddrStatus::Rebound(new_addr))
            }
        }
    }

    async fn release_listener(&self) -> Result<(), ProxyError> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.inner
            .listener_tx
            .send(ListenerCommand::Pause(ack_tx))
            .map_err(|_| {
                ProxyError::Io(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "proxy listener task is not running",
                ))
            })?;
        ack_rx.await.map_err(|_| {
            ProxyError::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "proxy listener task stopped before releasing the listener",
            ))
        })
    }

    fn send_listener(&self, listener: TcpListener) -> Result<(), ProxyError> {
        self.inner
            .listener_tx
            .send(ListenerCommand::Start(listener))
            .map_err(|_| {
                ProxyError::Io(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "proxy listener task is not running",
                ))
            })
    }

    /// Returns the playable URL for an existing registration, reflecting the
    /// proxy's current listener address (which changes after a rebound).
    pub fn url_for(&self, token: &str) -> Option<String> {
        let filename = {
            let registry = lock(&self.inner.registry);
            let entry = registry.get(token)?;
            let generation = self.inner.generation.load(Ordering::SeqCst);
            entry.url_generation.store(generation, Ordering::SeqCst);
            entry.filename.clone()
        };
        let base = format!("http://{}/stream/{}", self.addr(), token);
        Some(match filename {
            Some(name) if !name.is_empty() => {
                format!("{base}/{}", percent_encode_segment(&name))
            }
            _ => base,
        })
    }

    /// Whether the listener was given up since the URL of `token` was last
    /// handed out, so that a player still holding that URL has to load it
    /// again. Call [`Self::ensure_alive`] first.
    pub fn url_is_stale(&self, token: &str) -> bool {
        let generation = self.inner.generation.load(Ordering::SeqCst);
        lock(&self.inner.registry)
            .get(token)
            .is_some_and(|entry| entry.url_generation.load(Ordering::SeqCst) != generation)
    }

    /// Requests that in-flight retries for `token` skip their backoff wait and
    /// start a fresh retry budget window. Returns `false` if the token is not
    /// registered.
    pub fn retry_now(&self, token: &str) -> bool {
        let buffer = {
            let registry = lock(&self.inner.registry);
            registry.get(token).map(|entry| Arc::clone(&entry.buffer))
        };
        match buffer {
            Some(buffer) => {
                buffer.retry_now();
                true
            }
            None => false,
        }
    }

    /// Number of sources currently registered with the proxy.
    pub fn registration_count(&self) -> usize {
        lock(&self.inner.registry).len()
    }

    /// Pauses the accept loop without closing the listener; only available
    /// with the `test-hooks` feature so session tests can force a rebind.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub async fn test_pause_listener(&self) -> Result<(), ProxyError> {
        self.release_listener().await
    }

    /// Closes every open connection, as a system does to a suspended app.
    /// The listener and the registrations stay.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn test_cut_connections(&self) {
        std::mem::take(&mut *lock(&self.inner.cut)).cancel();
    }

    /// What has been asked of all registered sources. Only numbers: nothing
    /// here names a source or a file. Sources that were unregistered no longer
    /// count, so a total can go down.
    pub fn read_stats(&self) -> ReadStats {
        let buffers: Vec<_> = lock(&self.inner.registry)
            .values()
            .map(|entry| Arc::clone(&entry.buffer))
            .collect();
        let mut total = ReadStats::default();
        for buffer in buffers {
            total.add(buffer.stats());
        }
        total
    }

    /// Returns the current health state of a registered source.
    pub fn health(&self, token: &str) -> Option<SourceHealth> {
        let buffer = {
            let registry = lock(&self.inner.registry);
            registry.get(token).map(|entry| Arc::clone(&entry.buffer))
        };
        buffer.map(|buffer| buffer.health())
    }

    /// Subscribes to health changes of a registered source.
    pub fn subscribe_health(&self, token: &str) -> Option<watch::Receiver<SourceHealth>> {
        let buffer = {
            let registry = lock(&self.inner.registry);
            registry.get(token).map(|entry| Arc::clone(&entry.buffer))
        };
        buffer.map(|buffer| buffer.subscribe_health())
    }

    /// Reads health and delivery of the last byte in one consistent snapshot.
    /// Only the most recently started read request counts for delivery.
    pub fn check_end(&self, token: &str) -> Option<SourceEnd> {
        let entry = {
            let registry = lock(&self.inner.registry);
            registry.get(token).map(Arc::clone)
        };
        let entry = entry?;
        let delivery = lock(&entry.delivery);
        let health = entry.health_rx.borrow().clone();
        Some(SourceEnd {
            healthy: matches!(health, SourceHealth::Healthy),
            delivered_to_end: delivery.delivered_to_end(),
        })
    }

    /// Stops the listener and cancels all sources and active connections.
    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
        let entries: Vec<Arc<SourceEntry>> = {
            let mut registry = lock(&self.inner.registry);
            registry.drain().map(|(_, entry)| entry).collect()
        };
        for entry in entries {
            entry.cancel.cancel();
            entry.buffer.close();
        }
    }
}

impl Drop for LocalRangeProxy {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn probe_proxy_listener(addr: SocketAddr) -> bool {
    let connect = timeout(Duration::from_millis(500), TcpStream::connect(addr)).await;
    let mut stream = match connect {
        Ok(Ok(stream)) => stream,
        _ => return false,
    };
    let request = b"GET /__velox_probe HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    if timeout(Duration::from_millis(500), stream.write_all(request))
        .await
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 32];
    matches!(
        timeout(Duration::from_millis(500), stream.read(&mut buf)).await,
        Ok(Ok(n)) if n >= 12 && &buf[..12] == b"HTTP/1.1 404"
    )
}

enum AcceptOutcome {
    Keep,
    Replace(TcpListener),
    Pause(oneshot::Sender<()>),
    AcceptError(io::Error),
    Shutdown,
}

fn apply_listener_command(
    command: Option<ListenerCommand>,
    listener: &mut Option<TcpListener>,
    consecutive_errors: &mut u32,
) -> bool {
    match command {
        Some(ListenerCommand::Start(next)) => {
            *listener = Some(next);
            *consecutive_errors = 0;
            true
        }
        Some(ListenerCommand::Pause(ack)) => {
            *listener = None;
            let _ = ack.send(());
            true
        }
        None => false,
    }
}

async fn run_accept_loop(
    inner: Arc<ProxyInner>,
    initial_listener: TcpListener,
    mut cmd_rx: mpsc::UnboundedReceiver<ListenerCommand>,
) {
    let mut listener = Some(initial_listener);
    let mut consecutive_errors: u32 = 0;
    let mut delay_next: Option<Duration> = None;
    loop {
        #[cfg(test)]
        inner
            .wakeups
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if inner.shutdown.is_cancelled() {
            break;
        }
        if let Some(delay) = delay_next.take() {
            let mut exit = false;
            tokio::select! {
                biased;
                _ = inner.shutdown.cancelled() => {
                    exit = true;
                }
                cmd = cmd_rx.recv() => {
                    if !apply_listener_command(cmd, &mut listener, &mut consecutive_errors) {
                        exit = true;
                    }
                }
                _ = tokio::time::sleep(delay) => {}
            }
            if exit {
                break;
            }
            continue;
        }
        let current = match listener.take() {
            Some(current) => current,
            None => {
                tokio::select! {
                    biased;
                    _ = inner.shutdown.cancelled() => break,
                    cmd = cmd_rx.recv() => {
                        if !apply_listener_command(cmd, &mut listener, &mut consecutive_errors) {
                            break;
                        }
                    }
                }
                continue;
            }
        };
        let accept_fut = async {
            #[cfg(test)]
            if inner.take_injected_accept_error() {
                tokio::task::yield_now().await;
                return Err(io::Error::other("injected accept error"));
            }
            current.accept().await
        };
        let outcome = tokio::select! {
            biased;
            _ = inner.shutdown.cancelled() => AcceptOutcome::Shutdown,
            cmd = cmd_rx.recv() => match cmd {
                Some(ListenerCommand::Start(next)) => AcceptOutcome::Replace(next),
                Some(ListenerCommand::Pause(ack)) => AcceptOutcome::Pause(ack),
                None => AcceptOutcome::Shutdown,
            },
            res = accept_fut => match res {
                Ok((stream, peer)) => {
                    if peer.ip().is_loopback() {
                        let connection_inner = Arc::clone(&inner);
                        #[cfg(feature = "test-hooks")]
                        let cut = lock(&inner.cut).clone();
                        tokio::spawn(async move {
                            let serve = handle_connection(stream, connection_inner);
                            #[cfg(feature = "test-hooks")]
                            tokio::select! {
                                _ = cut.cancelled() => {}
                                _ = serve => {}
                            }
                            #[cfg(not(feature = "test-hooks"))]
                            serve.await;
                        });
                    }
                    AcceptOutcome::Keep
                }
                Err(err) => AcceptOutcome::AcceptError(err),
            },
        };
        match outcome {
            AcceptOutcome::Keep => {
                listener = Some(current);
                consecutive_errors = 0;
            }
            AcceptOutcome::Replace(next) => {
                drop(current);
                listener = Some(next);
                consecutive_errors = 0;
            }
            AcceptOutcome::Pause(ack) => {
                drop(current);
                let _ = ack.send(());
            }
            AcceptOutcome::Shutdown => {
                drop(current);
                break;
            }
            AcceptOutcome::AcceptError(err) => {
                #[cfg(test)]
                inner
                    .accept_errors_handled
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                consecutive_errors = consecutive_errors.saturating_add(1);
                tracing::warn!(
                    error = %err,
                    consecutive_errors,
                    "proxy accept failed"
                );
                if consecutive_errors >= ACCEPT_ERROR_REBIND_AFTER {
                    let listen_addr = match current.local_addr() {
                        Ok(addr) => addr,
                        Err(_) => *lock(&inner.addr),
                    };
                    drop(current);
                    inner.generation.fetch_add(1, Ordering::SeqCst);
                    #[cfg(test)]
                    let bound = if inner.take_injected_bind_error() {
                        Err(io::Error::from(io::ErrorKind::AddrInUse))
                    } else {
                        TcpListener::bind(listen_addr).await
                    };
                    #[cfg(not(test))]
                    let bound = TcpListener::bind(listen_addr).await;
                    match bound {
                        Ok(rebound) => {
                            tracing::info!(%listen_addr, "proxy listener rebound after repeated accept errors");
                            listener = Some(rebound);
                            consecutive_errors = 0;
                            delay_next = Some(ACCEPT_ERROR_RETRY_DELAY);
                        }
                        Err(bind_err) => {
                            tracing::warn!(
                                error = %bind_err,
                                "proxy could not rebind listener; waiting for ensure_alive"
                            );
                            listener = None;
                            consecutive_errors = 0;
                        }
                    }
                } else {
                    listener = Some(current);
                    delay_next = Some(ACCEPT_ERROR_RETRY_DELAY);
                }
            }
        }
    }
}

enum HeaderReadError {
    Closed,
    TooLarge,
    Io,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
        return Some(pos);
    }
    buf.windows(2).position(|window| window == b"\n\n")
}

async fn read_header_block(read_half: &mut OwnedReadHalf) -> Result<Vec<u8>, HeaderReadError> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    loop {
        if let Some(end) = find_header_end(&buf) {
            buf.truncate(end);
            return Ok(buf);
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(HeaderReadError::TooLarge);
        }
        let remaining = MAX_HEADER_BYTES - buf.len();
        let want = remaining.min(tmp.len());
        let n = read_half
            .read(&mut tmp[..want])
            .await
            .map_err(|_| HeaderReadError::Io)?;
        if n == 0 {
            return Err(HeaderReadError::Closed);
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

struct ParsedRequest {
    method: String,
    target: String,
    range_header: Option<String>,
}

fn parse_request(head: &[u8]) -> Result<ParsedRequest, ()> {
    let text = std::str::from_utf8(head).map_err(|_| ())?;
    let mut lines = text.split('\n');
    let request_line = lines.next().ok_or(())?.trim_end_matches('\r');
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or(())?.to_string();
    let target = parts.next().ok_or(())?.to_string();
    let mut range_header = None;
    for raw in lines {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':').ok_or(())?;
        if name.trim().eq_ignore_ascii_case("range") {
            range_header = Some(value.trim().to_string());
        }
    }
    Ok(ParsedRequest {
        method,
        target,
        range_header,
    })
}

fn extract_token(target: &str) -> Option<&str> {
    let path = match target.split_once('?') {
        Some((path, _)) => path,
        None => target,
    };
    let path = match path.split_once('#') {
        Some((path, _)) => path,
        None => path,
    };
    let rest = path.strip_prefix("/stream/")?;
    let token = rest.split('/').next()?;
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

fn percent_encode_segment(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

async fn write_simple_response(
    writer: &mut OwnedWriteHalf,
    status: &str,
    extra_headers: &str,
) -> io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\n{extra_headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    writer.write_all(response.as_bytes()).await?;
    writer.flush().await
}

async fn handle_connection(stream: TcpStream, inner: Arc<ProxyInner>) {
    let (mut read_half, mut writer) = stream.into_split();
    let head = match timeout(HEADER_TIMEOUT, read_header_block(&mut read_half)).await {
        Ok(Ok(head)) => head,
        Ok(Err(HeaderReadError::TooLarge)) => {
            let _ =
                write_simple_response(&mut writer, "431 Request Header Fields Too Large", "").await;
            return;
        }
        Ok(Err(HeaderReadError::Closed)) | Ok(Err(HeaderReadError::Io)) | Err(_) => return,
    };
    let request = match parse_request(&head) {
        Ok(request) => request,
        Err(()) => {
            let _ = write_simple_response(&mut writer, "400 Bad Request", "").await;
            return;
        }
    };
    let token = match extract_token(&request.target) {
        Some(token) => token.to_string(),
        None => {
            let _ = write_simple_response(&mut writer, "404 Not Found", "").await;
            return;
        }
    };
    if !request.method.eq_ignore_ascii_case("GET") && !request.method.eq_ignore_ascii_case("HEAD") {
        let _ = write_simple_response(&mut writer, "405 Method Not Allowed", "").await;
        return;
    }
    let entry = {
        let registry = lock(&inner.registry);
        registry.get(&token).map(Arc::clone)
    };
    let Some(entry) = entry else {
        let _ = write_simple_response(&mut writer, "404 Not Found", "").await;
        return;
    };
    tokio::select! {
        biased;
        _ = entry.cancel.cancelled() => {}
        _ = inner.shutdown.cancelled() => {}
        _ = serve_source(
            Arc::clone(&entry),
            Arc::clone(&inner),
            request,
            writer,
            read_half,
        ) => {}
    }
}

fn status_for_source_error(err: &ProtocolError) -> &'static str {
    match err {
        ProtocolError::Unauthorized | ProtocolError::PermissionDenied(_) => "403 Forbidden",
        ProtocolError::NotFound(_) => "404 Not Found",
        ProtocolError::Timeout(_) => "504 Gateway Timeout",
        _ => "502 Bad Gateway",
    }
}

async fn serve_source(
    entry: Arc<SourceEntry>,
    inner: Arc<ProxyInner>,
    request: ParsedRequest,
    mut writer: OwnedWriteHalf,
    mut read_half: OwnedReadHalf,
) -> io::Result<()> {
    let total = entry.buffer.content_length();
    let mime = entry.buffer.content_type().to_string();
    if mime.contains('\r') || mime.contains('\n') {
        write_simple_response(&mut writer, "500 Internal Server Error", "").await?;
        return Ok(());
    }
    let (status_line, start, end) = match request.range_header.as_deref() {
        Some(header) => match parse_byte_range(header, total) {
            Some((start, end)) => ("HTTP/1.1 206 Partial Content", start, end),
            None => {
                let extra = format!("Content-Range: bytes */{total}\r\n");
                write_simple_response(&mut writer, "416 Range Not Satisfiable", &extra).await?;
                return Ok(());
            }
        },
        None => ("HTTP/1.1 200 OK", 0, total.saturating_sub(1)),
    };
    let content_len = if total == 0 { 0 } else { end - start + 1 };
    let mut headers = format!(
        "{status_line}\r\nContent-Type: {mime}\r\nAccept-Ranges: bytes\r\nContent-Length: {content_len}\r\nConnection: close\r\n"
    );
    if request.range_header.is_some() && total > 0 {
        headers.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
    }
    headers.push_str("\r\n");

    if request.method.eq_ignore_ascii_case("HEAD") || content_len == 0 {
        writer.write_all(headers.as_bytes()).await?;
        writer.flush().await?;
        return Ok(());
    }

    lock(&entry.delivery).begin(start, end, total);
    let mut cursor = start;
    let mut remaining = content_len;
    let first_step = (remaining as usize).min(256 * 1024);
    let first_chunk = match read_range_or_disconnect(
        &entry.buffer,
        &mut read_half,
        &inner.shutdown,
        cursor,
        first_step,
    )
    .await
    {
        RangeRead::Closed => return Ok(()),
        RangeRead::Data(Ok(chunk)) if !chunk.is_empty() => chunk,
        RangeRead::Data(Ok(_empty)) => {
            tracing::warn!(offset = cursor, "source returned no first data");
            write_simple_response(&mut writer, "502 Bad Gateway", "").await?;
            return Ok(());
        }
        RangeRead::Data(Err(err)) => {
            tracing::warn!(error = %err, offset = cursor, "source first read failed");
            write_simple_response(&mut writer, status_for_source_error(&err), "").await?;
            return Ok(());
        }
    };

    writer.write_all(headers.as_bytes()).await?;
    let take = first_chunk.len().min(remaining as usize);
    if writer.write_all(&first_chunk[..take]).await.is_err() {
        return Ok(());
    }
    cursor += take as u64;
    remaining -= take as u64;
    lock(&entry.delivery).hand_over(cursor);

    while remaining > 0 {
        let step = (remaining as usize).min(256 * 1024);
        match read_range_or_disconnect(&entry.buffer, &mut read_half, &inner.shutdown, cursor, step)
            .await
        {
            RangeRead::Closed => return Ok(()),
            RangeRead::Data(Ok(chunk)) if !chunk.is_empty() => {
                let take = chunk.len().min(remaining as usize);
                if writer.write_all(&chunk[..take]).await.is_err() {
                    return Ok(());
                }
                cursor += take as u64;
                remaining -= take as u64;
                lock(&entry.delivery).hand_over(cursor);
            }
            RangeRead::Data(Ok(_empty)) => {
                tracing::warn!(
                    offset = cursor,
                    remaining,
                    "source returned no data; closing response early"
                );
                return Ok(());
            }
            RangeRead::Data(Err(err)) => {
                tracing::warn!(error = %err, offset = cursor, remaining, "source read failed; closing response early");
                return Ok(());
            }
        }
    }
    let _ = writer.flush().await;
    Ok(())
}

enum RangeRead {
    Closed,
    Data(Result<Bytes, ProtocolError>),
}

async fn read_range_or_disconnect(
    buffer: &ReadAheadBuffer,
    read_half: &mut OwnedReadHalf,
    shutdown: &CancellationToken,
    offset: u64,
    len: usize,
) -> RangeRead {
    let read_fut = buffer.read_range(offset, len);
    tokio::pin!(read_fut);
    let mut byte = [0u8; 1];
    loop {
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => return RangeRead::Closed,
            result = &mut read_fut => return RangeRead::Data(result),
            read_res = read_half.read(&mut byte) => match read_res {
                Ok(0) => return RangeRead::Closed,
                Ok(_) => continue,
                Err(_) => return RangeRead::Closed,
            },
        }
    }
}

fn parse_byte_range(header: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = header.strip_prefix("bytes=")?.split(',').next()?.trim();
    let (start_str, end_str) = spec.split_once('-')?;

    if start_str.is_empty() {
        let suffix: u64 = end_str.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        Some((start, total - 1))
    } else {
        let start: u64 = start_str.parse().ok()?;
        if start >= total {
            return None;
        }
        let end = if end_str.is_empty() {
            total - 1
        } else {
            end_str.parse::<u64>().ok()?.min(total - 1)
        };
        if start > end {
            None
        } else {
            Some((start, end))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::BoxFuture;
    use bytes::Bytes;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    struct MemorySource(Bytes);

    impl MediaSource for MemorySource {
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

        fn content_length(&self) -> u64 {
            self.0.len() as u64
        }

        fn content_type(&self) -> &str {
            "video/mp4"
        }

        fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
            let start = (offset as usize).min(self.0.len());
            let end = (start + len).min(self.0.len());
            let slice = self.0.slice(start..end);
            Box::pin(async move { Ok(slice) })
        }
    }

    async fn fetch_body(addr: SocketAddr, path: &str) -> io::Result<(String, Vec<u8>)> {
        let mut stream = TcpStream::connect(addr).await?;
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await?;
        let pos = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing header terminator")
            })?;
        Ok((
            String::from_utf8_lossy(&response[..pos]).into_owned(),
            response[pos + 4..].to_vec(),
        ))
    }

    #[tokio::test]
    async fn url_for_tracks_current_port_and_token() -> Result<(), Box<dyn std::error::Error>> {
        let proxy = LocalRangeProxy::start().await?;
        let payload = Bytes::from_static(b"url-for-data");
        let (token, url) = proxy
            .register_source_with_filename(
                Arc::new(MemorySource(payload)),
                ReadAheadConfig::default(),
                "movie name.mkv",
            )
            .await;
        assert_eq!(proxy.url_for(&token), Some(url.clone()));
        assert_eq!(proxy.url_for("missing"), None);
        let old_addr = proxy.addr();
        let (ack_tx, ack_rx) = oneshot::channel();
        proxy
            .inner
            .listener_tx
            .send(ListenerCommand::Pause(ack_tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "listener send failed"))?;
        ack_rx.await?;
        let occupied = TcpListener::bind(old_addr).await?;
        let status = proxy.ensure_alive().await?;
        let new_addr = match status {
            ProxyAddrStatus::Rebound(addr) => addr,
            other => panic!("expected rebound, got {other:?}"),
        };
        let updated = proxy.url_for(&token).ok_or("missing url")?;
        assert!(updated.starts_with(&format!("http://{new_addr}/stream/{token}/")));
        assert_ne!(updated, url);
        drop(occupied);
        proxy.unregister_source(&token).await;
        assert_eq!(proxy.url_for(&token), None);
        Ok(())
    }

    #[tokio::test]
    async fn ensure_alive_recovers_same_port_and_old_url_works(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let proxy = LocalRangeProxy::start().await?;
        let payload = Bytes::from_static(b"0123456789abcdefghijklmnopqrstuvwxyz");
        let (token, url) = proxy
            .register_source(
                Arc::new(MemorySource(payload.clone())),
                ReadAheadConfig::default(),
            )
            .await;
        let old_addr = proxy.addr();
        let (ack_tx, ack_rx) = oneshot::channel();
        proxy
            .inner
            .listener_tx
            .send(ListenerCommand::Pause(ack_tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "listener send failed"))?;
        ack_rx.await?;
        assert!(!probe_proxy_listener(old_addr).await);
        let wakeups_before = proxy
            .inner
            .wakeups
            .load(std::sync::atomic::Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let wakeups_after = proxy
            .inner
            .wakeups
            .load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(wakeups_before, wakeups_after, "listener loop kept spinning");

        let status = proxy.ensure_alive().await?;
        assert_eq!(status, ProxyAddrStatus::Restarted);
        assert_eq!(proxy.addr(), old_addr);
        let old_path = url
            .strip_prefix(&format!("http://{old_addr}"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing url prefix"))?
            .to_string();
        let (head, body) = fetch_body(old_addr, &old_path).await?;
        assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
        assert_eq!(body, payload);
        assert!(proxy.retry_now(&token));
        Ok(())
    }

    async fn wait_for(mut condition: impl FnMut() -> bool, timeout: Duration) -> bool {
        let start = std::time::Instant::now();
        loop {
            if condition() {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    #[tokio::test]
    async fn ensure_alive_releases_held_listener_before_rebinding_same_port(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let proxy = LocalRangeProxy::start().await?;
        let payload = Bytes::from_static(b"held-listener-payload");
        let (_token, url) = proxy
            .register_source(
                Arc::new(MemorySource(payload.clone())),
                ReadAheadConfig::default(),
            )
            .await;
        let old_addr = proxy.addr();
        proxy
            .inner
            .force_probe_failure
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let status = proxy.ensure_alive().await?;
        assert_eq!(status, ProxyAddrStatus::Restarted);
        assert_eq!(proxy.addr(), old_addr);
        let path = url
            .strip_prefix(&format!("http://{old_addr}"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing url prefix"))?
            .to_string();
        let (head, body) = fetch_body(old_addr, &path).await?;
        assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
        assert_eq!(body, payload);
        Ok(())
    }

    #[tokio::test]
    async fn accept_error_once_keeps_old_address_usable() -> Result<(), Box<dyn std::error::Error>>
    {
        let proxy = LocalRangeProxy::start().await?;
        let payload = Bytes::from_static(b"accept-error-once");
        let (_token, url) = proxy
            .register_source(
                Arc::new(MemorySource(payload.clone())),
                ReadAheadConfig::default(),
            )
            .await;
        let old_addr = proxy.addr();
        proxy
            .inner
            .injected_accept_errors
            .store(1, std::sync::atomic::Ordering::SeqCst);
        assert!(
            wait_for(
                || proxy
                    .inner
                    .accept_errors_handled
                    .load(std::sync::atomic::Ordering::SeqCst)
                    >= 1,
                Duration::from_secs(1),
            )
            .await
        );
        let path = url
            .strip_prefix(&format!("http://{old_addr}"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing url prefix"))?
            .to_string();
        let (head, body) = fetch_body(old_addr, &path).await?;
        assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
        assert_eq!(body, payload);
        assert_eq!(proxy.addr(), old_addr);
        Ok(())
    }

    #[tokio::test]
    async fn accept_consecutive_errors_rebind_same_port_without_spinning(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let proxy = LocalRangeProxy::start().await?;
        let payload = Bytes::from_static(b"accept-consecutive-errors");
        let (_token, url) = proxy
            .register_source(
                Arc::new(MemorySource(payload.clone())),
                ReadAheadConfig::default(),
            )
            .await;
        let old_addr = proxy.addr();
        proxy.inner.injected_accept_errors.store(
            ACCEPT_ERROR_REBIND_AFTER as usize,
            std::sync::atomic::Ordering::SeqCst,
        );
        assert!(
            wait_for(
                || proxy
                    .inner
                    .accept_errors_handled
                    .load(std::sync::atomic::Ordering::SeqCst)
                    >= ACCEPT_ERROR_REBIND_AFTER as usize,
                Duration::from_secs(1),
            )
            .await
        );
        let mut connect_ready = false;
        let connect_deadline = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < connect_deadline {
            if TcpStream::connect(old_addr).await.is_ok() {
                connect_ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(connect_ready, "rebound listener did not come back");
        let path = url
            .strip_prefix(&format!("http://{old_addr}"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing url prefix"))?
            .to_string();
        let (head, body) = fetch_body(old_addr, &path).await?;
        assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
        assert_eq!(body, payload);
        assert_eq!(proxy.addr(), old_addr);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let wakeups_before = proxy
            .inner
            .wakeups
            .load(std::sync::atomic::Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let wakeups_after = proxy
            .inner
            .wakeups
            .load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(wakeups_before, wakeups_after, "accept loop kept spinning");
        Ok(())
    }

    /// The accept loop gives a listener up on its own and cannot bind again:
    /// only `ensure_alive` brings it back.
    #[tokio::test]
    async fn ensure_alive_brings_back_a_listener_that_could_not_be_rebound(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let proxy = LocalRangeProxy::start().await?;
        let payload = Bytes::from_static(b"abcdefghijklmnopqrstuvwxyz");
        let (token, _url) = proxy
            .register_source(
                Arc::new(MemorySource(payload.clone())),
                ReadAheadConfig::default(),
            )
            .await;
        let address = proxy.addr();
        proxy.inner.injected_bind_errors.store(1, Ordering::SeqCst);
        proxy
            .inner
            .injected_accept_errors
            .store(ACCEPT_ERROR_REBIND_AFTER as usize, Ordering::SeqCst);
        // Wakes the loop, which fails and gives the listener up.
        let _ = TcpStream::connect(address).await;
        timeout(Duration::from_secs(5), async {
            while TcpStream::connect(address).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        assert!(proxy.url_is_stale(&token));
        assert_eq!(proxy.ensure_alive().await?, ProxyAddrStatus::Restarted);
        assert!(proxy.url_for(&token).is_some());
        assert!(!proxy.url_is_stale(&token));
        let (head, body) = fetch_body(address, &format!("/stream/{token}")).await?;
        assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
        assert_eq!(body, payload);
        assert_eq!(proxy.ensure_alive().await?, ProxyAddrStatus::Unchanged);
        Ok(())
    }

    #[tokio::test]
    async fn ensure_alive_reports_new_port_when_old_port_taken(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let proxy = LocalRangeProxy::start().await?;
        let payload = Bytes::from_static(b"abcdefghijklmnopqrstuvwxyz");
        let (token, _url) = proxy
            .register_source(
                Arc::new(MemorySource(payload.clone())),
                ReadAheadConfig::default(),
            )
            .await;
        let old_addr = proxy.addr();
        let (ack_tx, ack_rx) = oneshot::channel();
        proxy
            .inner
            .listener_tx
            .send(ListenerCommand::Pause(ack_tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "listener send failed"))?;
        ack_rx.await?;
        let occupied = TcpListener::bind(old_addr).await?;
        let status = proxy.ensure_alive().await?;
        let new_addr = match status {
            ProxyAddrStatus::Rebound(addr) => addr,
            other => panic!("expected a rebound port, got {other:?}"),
        };
        assert_ne!(new_addr, old_addr);
        assert_eq!(proxy.addr(), new_addr);
        let path = format!("/stream/{token}");
        let (head, body) = fetch_body(new_addr, &path).await?;
        assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
        assert_eq!(body, payload);
        drop(occupied);
        Ok(())
    }
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    use crate::error::ProtocolError;
    use crate::source::BoxFuture;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    struct CutSource {
        data: Bytes,
        cut_at: u64,
        broken: AtomicBool,
    }

    impl MediaSource for CutSource {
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

        fn content_length(&self) -> u64 {
            self.data.len() as u64
        }

        fn content_type(&self) -> &str {
            "video/mp4"
        }

        fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
            let crosses_cut =
                offset < self.cut_at && offset.saturating_add(len as u64) > self.cut_at;
            let result =
                if self.broken.load(Ordering::SeqCst) && (crosses_cut || offset >= self.cut_at) {
                    Err(ProtocolError::Interrupted("connection cut".into()))
                } else {
                    let start = (offset as usize).min(self.data.len());
                    let end = (start + len).min(self.data.len());
                    Ok(self.data.slice(start..end))
                };
            Box::pin(async move { result })
        }
    }

    async fn fetch_range(
        addr: SocketAddr,
        path: &str,
        range: &str,
    ) -> io::Result<(String, Vec<u8>)> {
        let mut stream = TcpStream::connect(addr).await?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nRange: {range}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await?;
        let mut response = Vec::new();
        let _ = timeout(Duration::from_secs(5), stream.read_to_end(&mut response)).await;
        let pos = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing header"))?;
        Ok((
            String::from_utf8_lossy(&response[..pos]).into_owned(),
            response[pos + 4..].to_vec(),
        ))
    }

    async fn wait_for(mut condition: impl FnMut() -> bool, limit: Duration) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < limit {
            if condition() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        false
    }

    async fn wait_for_end(
        proxy: &LocalRangeProxy,
        token: &str,
        wanted: SourceEnd,
    ) -> Result<(), String> {
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if proxy.check_end(token) == Some(wanted) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        Err(format!(
            "wanted {wanted:?}, got {:?}",
            proxy.check_end(token)
        ))
    }

    #[tokio::test]
    async fn check_end_tracks_only_the_latest_request_and_retry_reannounces(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let proxy = LocalRangeProxy::start().await?;
        let data = Bytes::from(vec![b'x'; 4096]);
        let source = Arc::new(CutSource {
            data,
            cut_at: 2048,
            broken: AtomicBool::new(false),
        });
        let config = ReadAheadConfig {
            retry_timeout: Duration::from_secs(10),
            ..ReadAheadConfig::passthrough()
        };
        let (token, url) = proxy.register_source(source.clone(), config).await;
        let path = url
            .strip_prefix(&format!("http://{}", proxy.addr()))
            .unwrap_or_default();
        let mut health = proxy
            .subscribe_health(&token)
            .ok_or("missing registration")?;
        let _ = health.borrow_and_update();

        // Reading the tail to inspect an index delivers the last byte, but a
        // later request from the beginning resets delivery.
        let (head, body) = fetch_range(proxy.addr(), path, "bytes=4090-4095").await?;
        assert!(head.starts_with("HTTP/1.1 206"), "head: {head}");
        assert_eq!(body.len(), 6);
        wait_for_end(
            &proxy,
            &token,
            SourceEnd {
                healthy: true,
                delivered_to_end: true,
            },
        )
        .await?;
        let (_, body) = fetch_range(proxy.addr(), path, "bytes=0-99").await?;
        assert_eq!(body.len(), 100);
        assert_eq!(
            proxy.check_end(&token),
            Some(SourceEnd {
                healthy: true,
                delivered_to_end: false,
            })
        );

        // A cut in the middle makes the source unhealthy; recovering it does
        // not turn the interrupted request into a completed file.
        source.broken.store(true, Ordering::SeqCst);
        let addr = proxy.addr();
        let cut_path = path.to_string();
        let cut = tokio::spawn(async move { fetch_range(addr, &cut_path, "bytes=0-4095").await });
        assert!(
            wait_for(
                || matches!(
                    *health.borrow_and_update(),
                    SourceHealth::Reconnecting { .. }
                ),
                Duration::from_secs(2),
            )
            .await,
            "health did not report the cut: {:?}",
            health.borrow()
        );
        assert_eq!(
            proxy.check_end(&token),
            Some(SourceEnd {
                healthy: false,
                delivered_to_end: false,
            })
        );
        source.broken.store(false, Ordering::SeqCst);
        assert!(proxy.retry_now(&token));
        assert!(
            wait_for(
                || *health.borrow_and_update() == SourceHealth::Healthy,
                Duration::from_secs(2),
            )
            .await,
            "health did not recover"
        );
        cut.abort();
        let _ = cut.await;
        for _ in 0..50 {
            assert!(proxy.retry_now(&token));
            assert!(
                timeout(Duration::from_secs(1), health.changed())
                    .await
                    .is_ok_and(|changed| changed.is_ok()),
                "retry did not reannounce health"
            );
            assert_eq!(*health.borrow_and_update(), SourceHealth::Healthy);
        }

        let (_, body) = fetch_range(proxy.addr(), path, "bytes=2048-2200").await?;
        assert_eq!(body.len(), 153);
        wait_for_end(
            &proxy,
            &token,
            SourceEnd {
                healthy: true,
                delivered_to_end: false,
            },
        )
        .await?;

        proxy.unregister_source(&token).await;
        assert_eq!(proxy.check_end(&token), None);
        assert!(!proxy.retry_now(&token));
        assert!(
            timeout(Duration::from_secs(1), health.changed())
                .await
                .is_ok_and(|changed| changed.is_err()),
            "health subscription was not released with the registration"
        );
        Ok(())
    }
}
