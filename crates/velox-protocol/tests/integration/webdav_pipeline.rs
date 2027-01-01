use crate::common;

use common::{write_response, FakeServer};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use velox_protocol::{Auth, FileSystem, LocalRangeProxy, ReadAheadConfig, WebDavFileSystem};

const TOTAL_SIZE: u64 = 200 * 1024 * 1024;
const DISCONNECT_AFTER: u64 = 20 * 1024 * 1024;
const RECOVERY_DELAY: Duration = Duration::from_secs(5);
const PATTERN_LEN: usize = 4096;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn pattern() -> &'static [u8; PATTERN_LEN] {
    static PATTERN: std::sync::OnceLock<[u8; PATTERN_LEN]> = std::sync::OnceLock::new();
    PATTERN.get_or_init(|| {
        let mut p = [0u8; PATTERN_LEN];
        for (i, b) in p.iter_mut().enumerate() {
            *b = ((i * 37 + 11) % 251) as u8;
        }
        p
    })
}

fn fill_pattern(buf: &mut [u8], offset: u64) {
    let pattern = pattern();
    let mut pos = 0usize;
    let mut start = (offset as usize) % PATTERN_LEN;
    while pos < buf.len() {
        let take = (PATTERN_LEN - start).min(buf.len() - pos);
        buf[pos..pos + take].copy_from_slice(&pattern[start..start + take]);
        pos += take;
        start = 0;
    }
}

struct ServerState {
    served: u64,
    disconnected: bool,
    pause_until: Option<Instant>,
}

#[tokio::test]
#[ignore]
async fn webdav_200mb_through_buffer_proxy_with_5s_disconnect() {
    let state = Arc::new(Mutex::new(ServerState {
        served: 0,
        disconnected: false,
        pause_until: None,
    }));
    let state_handler = Arc::clone(&state);
    let server = FakeServer::start(move |req, mut stream| {
        let state = Arc::clone(&state_handler);
        Box::pin(async move {
            if req.method == "HEAD" {
                let size = TOTAL_SIZE.to_string();
                let _ = write_response(
                    &mut stream,
                    200,
                    &[
                        ("Content-Length", size.as_str()),
                        ("ETag", "\"big\""),
                        ("Content-Type", "application/octet-stream"),
                    ],
                    b"",
                )
                .await;
                return;
            }
            if req.method != "GET" {
                let _ = write_response(&mut stream, 405, &[], b"").await;
                return;
            }
            let Some(range) = req.header("range") else {
                let _ = write_response(&mut stream, 400, &[], b"").await;
                return;
            };
            let (start, end) = range
                .trim_start_matches("bytes=")
                .split_once('-')
                .map(|(a, b)| (a.parse::<u64>().unwrap(), b.parse::<u64>().unwrap()))
                .unwrap();
            let len = end - start + 1;
            let (trigger, wait) = {
                let mut st = state.lock().unwrap();
                if st.disconnected {
                    let pause = st.pause_until.unwrap();
                    let now = Instant::now();
                    (false, pause.saturating_duration_since(now))
                } else if st.served >= DISCONNECT_AFTER {
                    st.disconnected = true;
                    st.pause_until = Some(Instant::now() + RECOVERY_DELAY);
                    (true, Duration::ZERO)
                } else {
                    (false, Duration::ZERO)
                }
            };
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            let headers = [
                ("Content-Range", format!("bytes {start}-{end}/{TOTAL_SIZE}")),
                ("Content-Length", len.to_string()),
                ("ETag", "\"big\"".to_string()),
                ("Last-Modified", "Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
                ("Content-Type", "application/octet-stream".to_string()),
            ];
            let header_refs: Vec<(&str, &str)> =
                headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\n{}Connection: close\r\n\r\n",
                header_refs
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}\r\n"))
                    .collect::<String>()
            );
            if stream.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            let mut offset = start;
            let mut remaining = len;
            let mut sent = 0u64;
            let mut buf = vec![0u8; 64 * 1024];
            while remaining > 0 {
                let take = (buf.len() as u64).min(remaining) as usize;
                fill_pattern(&mut buf[..take], offset);
                if stream.write_all(&buf[..take]).await.is_err() {
                    return;
                }
                offset += take as u64;
                remaining -= take as u64;
                sent += take as u64;
                if trigger && sent >= 64 * 1024 {
                    let _ = stream.shutdown().await;
                    return;
                }
                let _ = tokio::task::yield_now().await;
            }
            let _ = stream.flush().await;
            let mut st = state.lock().unwrap();
            if trigger {
                st.pause_until = Some(Instant::now() + RECOVERY_DELAY);
                st.served += sent;
            } else {
                st.served += sent;
            }
        })
    })
    .await;

    let base = format!("{}/dav/", server.base_url());
    let fs = WebDavFileSystem::new(&base, Auth::none()).unwrap();
    let source = fs.open("movie.bin").await.unwrap();
    assert_eq!(source.content_length(), TOTAL_SIZE);
    assert_eq!(source.content_type(), "application/octet-stream");
    let proxy = LocalRangeProxy::start().await.unwrap();
    let config = ReadAheadConfig {
        chunk_size: 1024 * 1024,
        prefetch_chunks: 3,
        max_cached_bytes: 16 * 1024 * 1024,
        retry_timeout: Duration::from_secs(45),
        read_timeout: Duration::from_secs(15),
        ..ReadAheadConfig::default()
    };
    let (token, url) = proxy.register_source(source, config).await;
    let started = Instant::now();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut response = client.get(&url).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let expected = {
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1024 * 1024];
        let mut offset = 0u64;
        while offset < TOTAL_SIZE {
            let take = (buf.len() as u64).min(TOTAL_SIZE - offset) as usize;
            fill_pattern(&mut buf[..take], offset);
            hasher.update(&buf[..take]);
            offset += take as u64;
        }
        hex(hasher.finalize().as_ref())
    };
    let mut hasher = Sha256::new();
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.unwrap() {
        received += chunk.len() as u64;
        hasher.update(&chunk);
    }
    let actual = hex(hasher.finalize().as_ref());
    let elapsed = started.elapsed();
    assert_eq!(received, TOTAL_SIZE);
    assert_eq!(actual, expected);
    {
        let st = state.lock().unwrap();
        assert!(st.disconnected, "server never hit mid-stream disconnect");
        assert!(
            elapsed >= RECOVERY_DELAY,
            "elapsed {:?} < recovery delay",
            elapsed
        );
    }
    eprintln!(
        "200MB WebDAV -> ReadAheadBuffer -> LocalRangeProxy: {} bytes, sha256={}, elapsed={:?}",
        received, actual, elapsed
    );
    proxy.unregister_source(&token).await;
    proxy.shutdown();
}
