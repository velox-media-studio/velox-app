#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: HashMap<String, String>,
}

impl Request {
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or(&self.target)
    }

    pub fn query_pairs(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let Some(query) = self.target.split_once('?').map(|(_, query)| query) else {
            return out;
        };
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            out.insert(percent_decode(key), percent_decode(value));
        }
        out
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                if let Some(byte) = hex {
                    out.push(byte);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub delay: Duration,
    pub delay_before_body: Duration,
    pub declared_length: Option<usize>,
}

impl Response {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
            delay: Duration::ZERO,
            delay_before_body: Duration::ZERO,
            declared_length: None,
        }
    }

    pub fn json(status: u16, value: serde_json::Value) -> Self {
        Self::new(status)
            .header("Content-Type", "application/json")
            .body(value.to_string().into_bytes())
    }

    pub fn text(status: u16, value: &str) -> Self {
        Self::new(status)
            .header("Content-Type", "text/plain")
            .body(value.as_bytes().to_vec())
    }

    pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self::new(status)
            .header("Content-Type", content_type)
            .body(body)
    }

    pub fn header(mut self, key: &str, value: &str) -> Self {
        self.headers.push((key.to_string(), value.to_string()));
        self
    }

    pub fn body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }

    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    pub fn delay_before_body(mut self, delay: Duration) -> Self {
        self.delay_before_body = delay;
        self
    }

    pub fn declared_length(mut self, length: usize) -> Self {
        self.declared_length = Some(length);
        self
    }
}

pub struct TestServer {
    pub base_url: String,
    pub requests: Arc<Mutex<Vec<Request>>>,
    pub active_max: Arc<AtomicUsize>,
    handle: JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl TestServer {
    /// Returns once the port is closed, so no new connection is accepted.
    /// Dropping the server only asks it to stop.
    pub async fn stop(mut self) {
        self.handle.abort();
        let _ = (&mut self.handle).await;
    }
}

pub async fn start_server(
    handler: impl Fn(Request) -> Response + Send + Sync + 'static,
) -> TestServer {
    start_server_on(0, handler).await
}

pub async fn start_server_on(
    port: u16,
    handler: impl Fn(Request) -> Response + Send + Sync + 'static,
) -> TestServer {
    let listener = TcpListener::bind(("127.0.0.1", port)).await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let active = Arc::new(AtomicUsize::new(0));
    let active_max = Arc::new(AtomicUsize::new(0));
    let handler: Arc<dyn Fn(Request) -> Response + Send + Sync> = Arc::new(handler);
    let requests_clone = requests.clone();
    let active_clone = active.clone();
    let active_max_clone = active_max.clone();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let handler = handler.clone();
            let requests = requests_clone.clone();
            let active = active_clone.clone();
            let active_max = active_max_clone.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    match stream.read(&mut chunk).await {
                        Ok(0) => return,
                        Ok(read) => {
                            buffer.extend_from_slice(&chunk[..read]);
                            if let Some(index) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                                break index + 4;
                            }
                            if buffer.len() > 128 * 1024 {
                                return;
                            }
                        }
                        Err(_) => return,
                    }
                };
                let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
                let mut lines = head.split("\r\n");
                let Some(request_line) = lines.next() else {
                    return;
                };
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let target = parts.next().unwrap_or("").to_string();
                let mut headers = HashMap::new();
                for line in lines {
                    if let Some((key, value)) = line.split_once(':') {
                        headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
                    }
                }
                let request = Request {
                    method,
                    target,
                    headers,
                };
                requests.lock().unwrap().push(request.clone());
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                active_max.fetch_max(current, Ordering::SeqCst);
                let response = handler(request);
                if !response.delay.is_zero() {
                    tokio::time::sleep(response.delay).await;
                }
                let reason = match response.status {
                    200 => "OK",
                    201 => "Created",
                    204 => "No Content",
                    301 => "Moved Permanently",
                    302 => "Found",
                    400 => "Bad Request",
                    401 => "Unauthorized",
                    403 => "Forbidden",
                    404 => "Not Found",
                    410 => "Gone",
                    429 => "Too Many Requests",
                    500 => "Internal Server Error",
                    502 => "Bad Gateway",
                    503 => "Service Unavailable",
                    _ => "Status",
                };
                let mut head = format!("HTTP/1.1 {} {}\r\n", response.status, reason);
                let has_length = response
                    .headers
                    .iter()
                    .any(|(key, _)| key.eq_ignore_ascii_case("content-length"));
                for (key, value) in &response.headers {
                    head.push_str(&format!("{key}: {value}\r\n"));
                }
                if !has_length {
                    let length = response.declared_length.unwrap_or(response.body.len());
                    head.push_str(&format!("Content-Length: {length}\r\n"));
                }
                head.push_str("Connection: close\r\n\r\n");
                if stream.write_all(head.as_bytes()).await.is_err() {
                    active.fetch_sub(1, Ordering::SeqCst);
                    return;
                }
                let _ = stream.flush().await;
                if !response.delay_before_body.is_zero() {
                    tokio::time::sleep(response.delay_before_body).await;
                }
                if !response.body.is_empty() {
                    let _ = stream.write_all(&response.body).await;
                }
                let _ = stream.flush().await;
                let _ = stream.shutdown().await;
                active.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    TestServer {
        base_url: format!("http://{addr}"),
        requests,
        active_max,
        handle,
    }
}
