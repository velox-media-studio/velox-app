#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use md5::Md5;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct RawRequest {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RawRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or(&self.target)
    }
}

#[derive(Debug, Clone)]
pub enum TestResponse {
    Response {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Hang,
    Close,
    Delayed {
        delay: std::time::Duration,
        inner: Box<TestResponse>,
    },
    Raw {
        bytes: Vec<u8>,
    },
}

impl TestResponse {
    pub fn status(status: u16, body: &str) -> Self {
        Self::Response {
            status,
            headers: vec![("Content-Type".into(), "application/xml".into())],
            body: body.as_bytes().to_vec(),
        }
    }
    pub fn empty(status: u16) -> Self {
        Self::Response {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
    pub fn redirect(status: u16, location: &str) -> Self {
        Self::Response {
            status,
            headers: vec![("Location".into(), location.into())],
            body: Vec::new(),
        }
    }
}

pub type Handler = Arc<dyn Fn(RawRequest) -> TestResponse + Send + Sync>;

pub struct TestServer {
    pub addr: SocketAddr,
    cancel: CancellationToken,
    accept: Option<tokio::task::JoinHandle<()>>,
    pub requests: Arc<AtomicUsize>,
    pub authorizations: Arc<Mutex<Vec<String>>>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl TestServer {
    /// Returns once the port is closed, so no later request is answered.
    /// Dropping the server only asks it to stop.
    pub async fn stop(mut self) {
        self.cancel.cancel();
        if let Some(accept) = self.accept.take() {
            accept.await.expect("accept loop");
        }
    }
}

pub async fn write_response<S: AsyncWrite + Unpin>(stream: &mut S, response: TestResponse) {
    match response {
        TestResponse::Response {
            status,
            headers,
            body,
        } => {
            let reason = match status {
                200 => "OK",
                206 => "Partial Content",
                207 => "Multi-Status",
                301 => "Moved Permanently",
                302 => "Found",
                400 => "Bad Request",
                401 => "Unauthorized",
                403 => "Forbidden",
                404 => "Not Found",
                405 => "Method Not Allowed",
                _ => "Status",
            };
            let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
            for (name, value) in headers {
                out.push_str(&format!("{name}: {value}\r\n"));
            }
            out.push_str(&format!("Content-Length: {}\r\n", body.len()));
            out.push_str("Connection: close\r\n\r\n");
            let _ = stream.write_all(out.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.flush().await;
        }
        TestResponse::Hang => {
            std::future::pending::<()>().await;
        }
        TestResponse::Close => {}
        TestResponse::Delayed { delay, inner } => {
            tokio::time::sleep(delay).await;
            Box::pin(write_response(stream, *inner)).await;
            return;
        }
        TestResponse::Raw { bytes } => {
            let _ = stream.write_all(&bytes).await;
            let _ = stream.flush().await;
        }
    }
    let _ = stream.shutdown().await;
}

async fn read_request<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S) -> Option<(RawRequest, S)> {
    let mut buf = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut temp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&temp[..n]);
        if buf.len() >= 2 && buf[0] == 0x16 && buf[1] == 0x03 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let line = lines.next()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    let len = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut temp).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&temp[..n]);
    }
    body.truncate(len);
    Some((
        RawRequest {
            method,
            target,
            headers,
            body,
        },
        stream,
    ))
}

async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin + Send>(
    stream: S,
    handler: Handler,
    authorizations: Arc<Mutex<Vec<String>>>,
) {
    let Some((req, mut stream)) = read_request(stream).await else {
        return;
    };
    if let Some(auth) = req.header("authorization") {
        authorizations.lock().unwrap().push(auth.to_string());
    }
    let response = handler(req);
    write_response(&mut stream, response).await;
}

pub async fn start_plain(handler: Handler) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    spawn_plain(listener, handler)
}

/// Starts a server on an address an earlier one gave up, which can take a
/// moment to be free again.
pub async fn start_plain_on(addr: SocketAddr, handler: Handler) -> TestServer {
    for _ in 0..200 {
        if let Ok(listener) = TcpListener::bind(addr).await {
            return spawn_plain(listener, handler);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("address {addr} stayed taken");
}

fn spawn_plain(listener: TcpListener, handler: Handler) -> TestServer {
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let cancel_loop = cancel.clone();
    let requests = Arc::new(AtomicUsize::new(0));
    let authorizations = Arc::new(Mutex::new(Vec::new()));
    let requests_loop = Arc::clone(&requests);
    let auth_loop = Arc::clone(&authorizations);
    let accept = tokio::spawn(async move {
        loop {
            let stream = tokio::select! {
                biased;
                _ = cancel_loop.cancelled() => break,
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => stream,
                    Err(_) => break,
                }
            };
            requests_loop.fetch_add(1, Ordering::SeqCst);
            let handler = Arc::clone(&handler);
            let auth = Arc::clone(&auth_loop);
            tokio::spawn(async move { serve_connection(stream, handler, auth).await });
        }
    });
    TestServer {
        addr,
        cancel,
        accept: Some(accept),
        requests,
        authorizations,
    }
}

pub fn self_signed(names: Vec<String>) -> (CertificateDer<'static>, Vec<u8>, String) {
    let certified = rcgen::generate_simple_self_signed(names).unwrap();
    let cert_der = certified.cert.der().clone();
    let key = certified.signing_key.serialize_der();
    let fingerprint: String = Sha256::digest(cert_der.as_ref())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    (cert_der, key, fingerprint)
}

#[derive(Debug)]
struct DynamicResolver {
    first: Arc<CertifiedKey>,
    second: Arc<CertifiedKey>,
    use_second: Arc<AtomicBool>,
}

impl ResolvesServerCert for DynamicResolver {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        if self.use_second.load(Ordering::SeqCst) {
            Some(Arc::clone(&self.second))
        } else {
            Some(Arc::clone(&self.first))
        }
    }
}

fn certified_key(cert: CertificateDer<'static>, key_bytes: Vec<u8>) -> Arc<CertifiedKey> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_bytes));
    let signing_key = provider.key_provider.load_private_key(key_der).unwrap();
    Arc::new(CertifiedKey::new(vec![cert], signing_key))
}

pub async fn start_tls_dynamic(
    first_cert: CertificateDer<'static>,
    first_key: Vec<u8>,
    second_cert: CertificateDer<'static>,
    second_key: Vec<u8>,
    handler: Handler,
) -> (TestServer, Arc<AtomicBool>) {
    let use_second = Arc::new(AtomicBool::new(false));
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(DynamicResolver {
            first: certified_key(first_cert, first_key),
            second: certified_key(second_cert, second_key),
            use_second: Arc::clone(&use_second),
        }));
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let cancel_loop = cancel.clone();
    let requests = Arc::new(AtomicUsize::new(0));
    let authorizations = Arc::new(Mutex::new(Vec::new()));
    let requests_loop = Arc::clone(&requests);
    let auth_loop = Arc::clone(&authorizations);
    let accept = tokio::spawn(async move {
        loop {
            let stream = tokio::select! {
                biased;
                _ = cancel_loop.cancelled() => break,
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => stream,
                    Err(_) => break,
                }
            };
            requests_loop.fetch_add(1, Ordering::SeqCst);
            let acceptor = acceptor.clone();
            let handler = Arc::clone(&handler);
            let auth = Arc::clone(&auth_loop);
            tokio::spawn(async move {
                let Ok(stream) = acceptor.accept(stream).await else {
                    return;
                };
                serve_connection(stream, handler, auth).await;
            });
        }
    });
    (
        TestServer {
            addr,
            cancel,
            accept: Some(accept),
            requests,
            authorizations,
        },
        use_second,
    )
}

#[derive(Clone)]
pub enum ServerAuth {
    Anonymous,
    Basic {
        user: String,
        password: String,
    },
    AnyBasic {
        user: String,
        passwords: Vec<String>,
    },
    Digest {
        user: String,
        password: String,
    },
    BasicAndDigest {
        user: String,
        password: String,
    },
}

pub fn make_webdav_handler(
    auth: ServerAuth,
    login_attempts: Arc<AtomicUsize>,
    schemes_seen: Arc<Mutex<Vec<String>>>,
) -> Handler {
    Arc::new(move |req: RawRequest| {
        if req.path() == "/hang" {
            return TestResponse::Hang;
        }
        if req.path() == "/notdav" {
            return TestResponse::Response {
                status: 200,
                headers: vec![("Content-Type".into(), "text/html".into())],
                body: b"<html>no</html>".to_vec(),
            };
        }
        if req.path() == "/old/" || req.path() == "/old" {
            return TestResponse::redirect(301, "/dav/");
        }
        let allowed = match &auth {
            ServerAuth::Anonymous => true,
            ServerAuth::Basic { user, password } => check_basic(&req, user, password),
            ServerAuth::AnyBasic { user, passwords } => passwords
                .iter()
                .any(|password| check_basic(&req, user, password)),
            ServerAuth::Digest { user, password } => check_digest(&req, user, password),
            ServerAuth::BasicAndDigest { user, password } => {
                if let Some(header) = req.header("authorization") {
                    if header.starts_with("Digest ") {
                        check_digest(&req, user, password)
                    } else {
                        check_basic(&req, user, password)
                    }
                } else {
                    false
                }
            }
        };
        if let Some(header) = req.header("authorization") {
            login_attempts.fetch_add(1, Ordering::SeqCst);
            let scheme = header
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_lowercase();
            schemes_seen.lock().unwrap().push(scheme);
        }
        if !allowed {
            let mut challenges = Vec::new();
            match &auth {
                ServerAuth::Anonymous => {}
                ServerAuth::Basic { .. } | ServerAuth::AnyBasic { .. } => {
                    challenges.push((
                        "WWW-Authenticate".to_string(),
                        "Basic realm=\"test\"".to_string(),
                    ));
                }
                ServerAuth::Digest { .. } => {
                    challenges.push((
                        "WWW-Authenticate".to_string(),
                        "Digest realm=\"test\", nonce=\"n1\", algorithm=MD5, qop=\"auth\""
                            .to_string(),
                    ));
                }
                ServerAuth::BasicAndDigest { .. } => {
                    challenges.push((
                        "WWW-Authenticate".to_string(),
                        "Basic realm=\"test\"".to_string(),
                    ));
                    challenges.push((
                        "WWW-Authenticate".to_string(),
                        "Digest realm=\"test\", nonce=\"n1\", algorithm=MD5, qop=\"auth\""
                            .to_string(),
                    ));
                }
            }
            return TestResponse::Response {
                status: 401,
                headers: challenges,
                body: Vec::new(),
            };
        }
        if req.method == "PROPFIND" {
            let path = req.path().to_string();
            let body = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:">
<d:response><d:href>{path}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>{path}hello.mkv</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>4</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#
            );
            return TestResponse::Response {
                status: 207,
                headers: vec![(
                    "Content-Type".into(),
                    "application/xml; charset=utf-8".into(),
                )],
                body: body.as_bytes().to_vec(),
            };
        }
        if req.method == "GET" {
            if req.path().ends_with(".srt") {
                return TestResponse::Response {
                    status: 200,
                    headers: Vec::new(),
                    body: b"subtitle".to_vec(),
                };
            }
            return TestResponse::empty(404);
        }
        TestResponse::empty(405)
    })
}

fn check_basic(req: &RawRequest, user: &str, password: &str) -> bool {
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
    );
    req.header("authorization") == Some(expected.as_str())
}

fn md5_hex(data: &str) -> String {
    Md5::digest(data.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn digest_param(header: &str, name: &str) -> Option<String> {
    for part in header.split(',') {
        let part = part.trim();
        if let Some((key, value)) = part.split_once('=') {
            if key.trim().trim_start_matches("Digest ") == name {
                return Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

fn check_digest(req: &RawRequest, user: &str, password: &str) -> bool {
    let Some(header) = req.header("authorization") else {
        return false;
    };
    if !header.starts_with("Digest ") {
        return false;
    }
    let Some(username) = digest_param(header, "username") else {
        return false;
    };
    if username != user {
        return false;
    }
    let Some(uri) = digest_param(header, "uri") else {
        return false;
    };
    let Some(nonce) = digest_param(header, "nonce") else {
        return false;
    };
    let Some(response) = digest_param(header, "response") else {
        return false;
    };
    let nc = digest_param(header, "nc").unwrap_or_else(|| "00000001".into());
    let cnonce = digest_param(header, "cnonce").unwrap_or_default();
    let ha1 = md5_hex(&format!("{user}:test:{password}"));
    let ha2 = md5_hex(&format!("{}:{uri}", req.method));
    let expected = if digest_param(header, "qop").is_some() {
        md5_hex(&format!("{ha1}:{nonce}:{nc}:{cnonce}:auth:{ha2}"))
    } else {
        md5_hex(&format!("{ha1}:{nonce}:{ha2}"))
    };
    expected == response
}

pub async fn wait_for<T>(mut condition: impl FnMut() -> Option<T>) -> T {
    let mut found = None;
    super::wait_until("a test server condition", || {
        found = condition();
        found.is_some()
    })
    .await;
    found.expect("condition held")
}
