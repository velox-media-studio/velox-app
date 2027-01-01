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

    fn parallel_link(&self) -> Option<std::sync::Arc<crate::LinkState>> {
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
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await?;
    let pos = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing header terminator"))?;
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
async fn accept_error_once_keeps_old_address_usable() -> Result<(), Box<dyn std::error::Error>> {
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

mod delivery_tests {
    use super::super::*;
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

        fn parallel_link(&self) -> Option<std::sync::Arc<crate::LinkState>> {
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
