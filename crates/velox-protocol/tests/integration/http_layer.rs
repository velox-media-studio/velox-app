use crate::common;

use common::{write_head, write_response, FakeServer};
use md5::Md5;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use velox_protocol::{Auth, HttpClient, HttpConfig, MediaSource, ProtocolError};

fn client(config: HttpConfig) -> Arc<HttpClient> {
    HttpClient::new(config).unwrap()
}

fn client_for(config: HttpConfig, url: &str) -> Arc<HttpClient> {
    HttpClient::new_for_url(config, url).unwrap()
}

#[tokio::test]
async fn basic_bearer_headers_and_redaction() {
    let seen = Arc::new(Mutex::new(Vec::<Vec<(String, String)>>::new()));
    let seen_handler = Arc::clone(&seen);
    let server = FakeServer::start(move |req, mut stream| {
        seen_handler.lock().unwrap().push(req.headers.clone());
        Box::pin(async move {
            let authorized = matches!(
                req.header("authorization"),
                Some("Basic dXNlcjpwYXNz") | Some("Bearer tok123")
            ) || req.header("x-api-key") == Some("k9");
            if authorized {
                let _ = write_response(&mut stream, 200, &[], b"ok").await;
            } else {
                let _ = write_head(
                    &mut stream,
                    401,
                    &[("WWW-Authenticate", "Basic realm=\"x\"")],
                )
                .await;
            }
        })
    })
    .await;

    let basic = client_for(
        HttpConfig::default().with_auth(Auth::basic("user", "pass")),
        &server.base_url(),
    );
    assert_eq!(
        &basic
            .read_small(&format!("{}/a", server.base_url()), 100)
            .await
            .unwrap()[..],
        b"ok"
    );
    let bearer = client_for(
        HttpConfig::default().with_auth(Auth::bearer("tok123")),
        &server.base_url(),
    );
    assert_eq!(
        &bearer
            .read_small(&format!("{}/a", server.base_url()), 100)
            .await
            .unwrap()[..],
        b"ok"
    );
    let headers = client_for(
        HttpConfig::default().with_auth(Auth::headers(vec![(
            "X-Api-Key".to_string(),
            "k9".to_string(),
        )])),
        &server.base_url(),
    );
    assert_eq!(
        &headers
            .read_small(&format!("{}/a", server.base_url()), 100)
            .await
            .unwrap()[..],
        b"ok"
    );
    let wrong = client_for(
        HttpConfig::default().with_auth(Auth::basic("user", "bad")),
        &server.base_url(),
    );
    let err = wrong
        .read_small(&format!("{}/a", server.base_url()), 100)
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::Unauthorized));
    assert!(!err.is_transient());

    let debug_auth = format!("{:?}", Auth::basic("user", "supersecret"));
    assert!(!debug_auth.contains("supersecret"));
    let debug_bearer = format!("{:?}", Auth::bearer("tok-secret"));
    assert!(!debug_bearer.contains("tok-secret"));
    let debug_secret_client = client_for(
        HttpConfig::default().with_auth(Auth::basic("user", "hunter2")),
        &server.base_url(),
    );
    let debug_client = format!("{:?}", debug_secret_client);
    assert!(!debug_client.contains("hunter2"));

    let err = HttpClient::parse_url("http://user:pass@example.com/x").unwrap_err();
    assert!(matches!(err, ProtocolError::InvalidUrl(_)));
    assert!(!err.to_string().contains("pass"));
    let err = server
        .base_url()
        .replace("http://", "http://u:p@")
        .pipe(|url| {
            let c = client(HttpConfig::default());
            async move { c.read_small(&url, 10).await.unwrap_err() }
        })
        .await;
    assert!(matches!(err, ProtocolError::InvalidUrl(_)));
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

fn md5_hex(data: &[u8]) -> String {
    hex(&Md5::digest(data))
}
fn sha_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest_param(header: &str, key: &str) -> Option<String> {
    let lowered = header.to_ascii_lowercase();
    let key_lower = key.to_ascii_lowercase();
    let mut search = 0;
    while let Some(pos) = lowered[search..].find(&key_lower) {
        let idx = search + pos;
        let before_ok =
            idx == 0 || matches!(lowered.as_bytes()[idx - 1], b' ' | b',' | b'\t' | b'=');
        let after = idx + key_lower.len();
        let mut j = after;
        while j < lowered.len() && lowered.as_bytes()[j].is_ascii_whitespace() {
            j += 1;
        }
        if before_ok && j < lowered.len() && lowered.as_bytes()[j] == b'=' {
            j += 1;
            while j < lowered.len() && lowered.as_bytes()[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < header.len() && header.as_bytes()[j] == b'"' {
                let start = j + 1;
                let mut end = start;
                let bytes = header.as_bytes();
                while end < bytes.len() {
                    if bytes[end] == b'\\' {
                        end += 2;
                    } else if bytes[end] == b'"' {
                        break;
                    } else {
                        end += 1;
                    }
                }
                return Some(header[start..end].to_string());
            }
            let end = lowered[j..]
                .find(|c: char| c == ',' || c.is_ascii_whitespace())
                .map(|offset| j + offset)
                .unwrap_or(header.len());
            return Some(header[j..end].to_string());
        }
        search = after;
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn expected_digest(
    algo: &str,
    method: &str,
    uri: &str,
    user: &str,
    pass: &str,
    realm: &str,
    nonce: &str,
    nc: &str,
    cnonce: &str,
) -> String {
    let h = |s: String| {
        if algo == "SHA-256" {
            sha_hex(s.as_bytes())
        } else {
            md5_hex(s.as_bytes())
        }
    };
    let ha1 = h(format!("{user}:{realm}:{pass}"));
    let ha2 = h(format!("{method}:{uri}"));
    h(format!("{ha1}:{nonce}:{nc}:{cnonce}:auth:{ha2}"))
}

async fn run_digest(algo: &'static str, stale: bool) {
    struct State {
        nonce: String,
        old_nonce: Option<String>,
        stale_sent: bool,
        authed: usize,
    }
    let state = Arc::new(Mutex::new(State {
        nonce: "n1".to_string(),
        old_nonce: None,
        stale_sent: false,
        authed: 0,
    }));
    let state_handler = Arc::clone(&state);
    let server = FakeServer::start(move |req, mut stream| {
        let state_handler = Arc::clone(&state_handler);
        Box::pin(async move {
            enum Action {
                Ok,
                Stale,
                Challenge(String),
            }
            let action = {
                let mut st = state_handler.lock().unwrap();
                let current_nonce = st.nonce.clone();
                let auth = req.header("authorization").map(|s| s.to_string());
                let mut action = Action::Challenge(current_nonce.clone());
                if let Some(header) = auth {
                    if header.starts_with("Digest ") {
                        let nonce = digest_param(&header, "nonce").unwrap_or_default();
                        let username = digest_param(&header, "username").unwrap_or_default();
                        let uri = digest_param(&header, "uri").unwrap_or_default();
                        let response = digest_param(&header, "response").unwrap_or_default();
                        let nc = digest_param(&header, "nc").unwrap_or_default();
                        let cnonce = digest_param(&header, "cnonce").unwrap_or_default();
                        let qop = digest_param(&header, "qop").unwrap_or_default();
                        let expected = expected_digest(
                            algo,
                            &req.method,
                            &uri,
                            "user",
                            "pass",
                            "test",
                            &current_nonce,
                            &nc,
                            &cnonce,
                        );
                        if nonce == current_nonce
                            && username == "user"
                            && uri == req.target
                            && qop == "auth"
                            && response == expected
                        {
                            if stale && !st.stale_sent {
                                st.stale_sent = true;
                                st.old_nonce = Some(st.nonce.clone());
                                st.nonce = "n2".to_string();
                                action = Action::Stale;
                            } else {
                                st.authed += 1;
                                action = Action::Ok;
                            }
                        }
                    }
                }
                action
            };
            match action {
                Action::Ok => {
                    let _ = write_response(&mut stream, 200, &[], b"digest-ok").await;
                }
                Action::Stale => {
                    let challenge = format!(
                        "Digest realm=\"test\", nonce=\"n2\", algorithm={algo}, qop=\"auth\", stale=true"
                    );
                    let _ = write_head(&mut stream, 401, &[("WWW-Authenticate", &challenge)]).await;
                }
                Action::Challenge(nonce) => {
                    let challenge = format!(
                        "Digest realm=\"test\", nonce=\"{nonce}\", algorithm={algo}, qop=\"auth\""
                    );
                    let _ = write_head(&mut stream, 401, &[("WWW-Authenticate", &challenge)]).await;
                }
            }
        })
    })
    .await;
    let c = client_for(
        HttpConfig::default().with_auth(Auth::digest("user", "pass")),
        &server.base_url(),
    );
    let body = c
        .read_small(&format!("{}/digest", server.base_url()), 100)
        .await
        .unwrap();
    assert_eq!(&body[..], b"digest-ok");
    if stale {
        assert_eq!(state.lock().unwrap().authed, 1);
        assert!(state.lock().unwrap().stale_sent);
    }
}

#[tokio::test]
async fn digest_md5_sha256_and_stale_retry() {
    run_digest("MD5", false).await;
    run_digest("SHA-256", false).await;
    run_digest("MD5", true).await;
    run_digest("SHA-256", true).await;
}

#[tokio::test]
async fn digest_nonce_counts_are_concurrency_safe() {
    let seen_nc = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_handler = Arc::clone(&seen_nc);
    let server = FakeServer::start(move |req, mut stream| {
        let seen_handler = Arc::clone(&seen_handler);
        Box::pin(async move {
            let auth = req.header("authorization").map(|s| s.to_string());
            if let Some(header) = auth.filter(|h| h.starts_with("Digest ")) {
                let nonce = digest_param(&header, "nonce").unwrap_or_default();
                let uri = digest_param(&header, "uri").unwrap_or_default();
                let response = digest_param(&header, "response").unwrap_or_default();
                let nc = digest_param(&header, "nc").unwrap_or_default();
                let cnonce = digest_param(&header, "cnonce").unwrap_or_default();
                if nonce == "n1"
                    && response
                        == expected_digest(
                            "SHA-256",
                            &req.method,
                            &uri,
                            "user",
                            "pass",
                            "test",
                            "n1",
                            &nc,
                            &cnonce,
                        )
                {
                    seen_handler.lock().unwrap().push(nc);
                    let _ = write_response(&mut stream, 200, &[], b"ok").await;
                    return;
                }
            }
            let _ = write_head(
                &mut stream,
                401,
                &[(
                    "WWW-Authenticate",
                    "Digest realm=\"test\", nonce=\"n1\", algorithm=SHA-256, qop=\"auth\"",
                )],
            )
            .await;
        })
    })
    .await;
    let c = client_for(
        HttpConfig::default().with_auth(Auth::digest("user", "pass")),
        &server.base_url(),
    );
    let url = format!("{}/x", server.base_url());
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let c = Arc::clone(&c);
        let url = url.clone();
        tasks.push(tokio::spawn(async move {
            c.read_small(&url, 100).await.unwrap()
        }));
    }
    for task in tasks {
        assert_eq!(&task.await.unwrap()[..], b"ok");
    }
    let counts = seen_nc.lock().unwrap().clone();
    let unique: std::collections::HashSet<_> = counts.iter().collect();
    assert_eq!(counts.len(), 8);
    assert_eq!(unique.len(), 8);
}

#[tokio::test]
async fn redirects_strip_credentials_cross_origin_and_limit_hops() {
    let second_headers = Arc::new(Mutex::new(Vec::<Vec<(String, String)>>::new()));
    let second_headers_handler = Arc::clone(&second_headers);
    let second = FakeServer::start(move |req, mut stream| {
        second_headers_handler.lock().unwrap().push(req.headers);
        Box::pin(async move {
            let _ = write_response(&mut stream, 200, &[], b"second").await;
        })
    })
    .await;
    let second_url = format!("{}/target", second.base_url());
    let first = FakeServer::start(move |req, mut stream| {
        let second_url = second_url.clone();
        Box::pin(async move {
            if req.path() == "/same" {
                let _ = write_head(&mut stream, 302, &[("Location", "/same2")]).await;
            } else if req.path() == "/same2" {
                if req.header("authorization") == Some("Basic dXNlcjpwYXNz")
                    && req.header("x-custom") == Some("yes")
                {
                    let _ = write_response(&mut stream, 200, &[], b"same").await;
                } else {
                    let _ = write_response(&mut stream, 500, &[], b"missing auth").await;
                }
            } else if req.path() == "/start" {
                let _ = write_head(&mut stream, 302, &[("Location", &second_url)]).await;
            } else if req.target.starts_with("/loop") {
                let _ = write_head(&mut stream, 302, &[("Location", "/loop")]).await;
            } else {
                let _ = write_response(&mut stream, 404, &[], b"").await;
            }
        })
    })
    .await;
    let c = client_for(
        HttpConfig::default().with_auth(Auth::headers(vec![
            (
                "Authorization".to_string(),
                "Basic dXNlcjpwYXNz".to_string(),
            ),
            ("X-Custom".to_string(), "yes".to_string()),
        ])),
        &first.base_url(),
    );
    assert_eq!(
        &c.read_small(&format!("{}/same", first.base_url()), 100)
            .await
            .unwrap()[..],
        b"same"
    );
    assert_eq!(
        &c.read_small(&format!("{}/start", first.base_url()), 100)
            .await
            .unwrap()[..],
        b"second"
    );
    for headers in second_headers.lock().unwrap().iter() {
        for (name, _) in headers {
            assert!(!name.eq_ignore_ascii_case("authorization"));
            assert!(!name.eq_ignore_ascii_case("x-custom"));
        }
    }
    let err = c
        .read_small(&format!("{}/loop", first.base_url()), 100)
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::InvalidResponse(_)));
}

async fn open_source(server: &FakeServer, path: &str) -> velox_protocol::HttpMediaSource {
    let c = client_for(HttpConfig::default(), &server.base_url());
    c.open_media_source(&format!("{}{}", server.base_url(), path))
        .await
        .unwrap()
}

#[tokio::test]
async fn range_validation_and_change_detection() {
    struct State {
        mode: u32,
        saw_identity: bool,
        saw_if_range: bool,
    }
    let state = Arc::new(Mutex::new(State {
        mode: 0,
        saw_identity: false,
        saw_if_range: false,
    }));
    let state_handler = Arc::clone(&state);
    let server = FakeServer::start(move |req, mut stream| {
        let state_handler = Arc::clone(&state_handler);
        Box::pin(async move {
            if req.header("range") == Some("bytes=0-0")
                && !state_handler.lock().unwrap().saw_if_range
            {
                let _ = write_response(
                    &mut stream,
                    206,
                    &[
                        ("Content-Range", "bytes 0-0/10"),
                        ("Content-Type", "video/mp4"),
                        ("ETag", "\"v1\""),
                        ("Last-Modified", "Wed, 21 Oct 2015 07:28:00 GMT"),
                    ],
                    b"0",
                )
                .await;
                return;
            }
            let mode = {
                let mut st = state_handler.lock().unwrap();
                st.saw_identity = req.header("accept-encoding") == Some("identity");
                st.saw_if_range = req.header("if-range") == Some("\"v1\"");
                st.mode
            };
            let (status, extra, body): (u16, Vec<(&str, &str)>, &[u8]) = match mode {
                0 => (206, vec![("Content-Range", "bytes 0-4/10")], b"01234"),
                1 => (206, vec![("Content-Range", "bytes 2-6/10")], b"23456"),
                2 => (206, vec![("Content-Range", "bytes 0-5/10")], b"012345"),
                3 => (206, vec![("Content-Range", "bytes 0-4/10")], b"012"),
                4 => (206, vec![("Content-Range", "bytes 0-4/11")], b"01234"),
                5 => (
                    206,
                    vec![("Content-Range", "bytes 0-4/10"), ("ETag", "\"v2\"")],
                    b"01234",
                ),
                6 => (
                    206,
                    vec![
                        ("Content-Range", "bytes 0-4/10"),
                        ("Last-Modified", "Thu, 22 Oct 2015 07:28:00 GMT"),
                    ],
                    b"01234",
                ),
                7 => (200, vec![], b"0123456789"),
                9 => (
                    200,
                    vec![("ETag", "\"v2\""), ("Content-Length", "10")],
                    b"0123456789",
                ),
                10 => (
                    206,
                    vec![("Content-Range", "bytes 0-4/10"), ("ETag", "W/\"v1\"")],
                    b"01234",
                ),
                _ => (412, vec![], b""),
            };
            let _ = write_response(&mut stream, status, &extra, body).await;
        })
    })
    .await;
    let source = open_source(&server, "/video.mp4").await;
    assert_eq!(source.content_length(), 10);
    assert_eq!(source.content_type(), "video/mp4");

    let body = source.read_at(0, 5).await.unwrap();
    assert_eq!(&body[..], b"01234");
    {
        let st = state.lock().unwrap();
        assert!(st.saw_identity);
        assert!(!st.saw_if_range, "If-Range must not be sent");
    }

    state.lock().unwrap().mode = 1;
    assert!(matches!(
        source.read_at(0, 5).await,
        Err(ProtocolError::InvalidResponse(_))
    ));
    state.lock().unwrap().mode = 2;
    assert!(matches!(
        source.read_at(0, 5).await,
        Err(ProtocolError::InvalidResponse(_))
    ));
    state.lock().unwrap().mode = 3;
    let err = source.read_at(0, 5).await.unwrap_err();
    assert!(matches!(err, ProtocolError::Interrupted(_)));
    assert!(err.is_transient());
    state.lock().unwrap().mode = 4;
    assert!(matches!(
        source.read_at(0, 5).await,
        Err(ProtocolError::SourceChanged)
    ));
    state.lock().unwrap().mode = 5;
    assert!(matches!(
        source.read_at(0, 5).await,
        Err(ProtocolError::SourceChanged)
    ));
    state.lock().unwrap().mode = 6;
    assert!(matches!(
        source.read_at(0, 5).await,
        Err(ProtocolError::SourceChanged)
    ));
    state.lock().unwrap().mode = 7;
    assert!(matches!(
        source.read_at(0, 5).await,
        Err(ProtocolError::RangeNotSupported)
    ));
    state.lock().unwrap().mode = 9;
    assert!(matches!(
        source.read_at(0, 5).await,
        Err(ProtocolError::SourceChanged)
    ));
    state.lock().unwrap().mode = 10;
    assert_eq!(&source.read_at(0, 5).await.unwrap()[..], b"01234");
    state.lock().unwrap().mode = 8;
    assert!(matches!(
        source.read_at(0, 5).await,
        Err(ProtocolError::SourceChanged)
    ));
}

#[tokio::test]
async fn range_not_supported_is_distinct_and_no_head_is_used() {
    let head_seen = Arc::new(Mutex::new(false));
    let head_seen_handler = Arc::clone(&head_seen);
    let server = FakeServer::start(move |req, mut stream| {
        let head_seen = Arc::clone(&head_seen_handler);
        Box::pin(async move {
            if req.method == "HEAD" {
                *head_seen.lock().unwrap() = true;
                let _ = write_head(&mut stream, 405, &[]).await;
                return;
            }
            if req.header("range") == Some("bytes=0-0") {
                let _ = write_response(
                    &mut stream,
                    206,
                    &[
                        ("Content-Range", "bytes 0-0/10"),
                        ("Content-Type", "video/mp4"),
                        ("ETag", "\"v1\""),
                        ("Last-Modified", "Wed, 21 Oct 2015 07:28:00 GMT"),
                    ],
                    b"0",
                )
                .await;
            } else if req.header("range") == Some("bytes=0-4") {
                let _ = write_response(
                    &mut stream,
                    200,
                    &[
                        ("Content-Length", "10"),
                        ("ETag", "\"v1\""),
                        ("Last-Modified", "Wed, 21 Oct 2015 07:15:00 GMT"),
                    ],
                    b"0123456789",
                )
                .await;
            } else {
                let _ = write_response(&mut stream, 416, &[], b"").await;
            }
        })
    })
    .await;
    let source = open_source(&server, "/file").await;
    let err = source.read_at(0, 5).await.unwrap_err();
    assert!(matches!(err, ProtocolError::SourceChanged));
    assert!(!*head_seen.lock().unwrap(), "HEAD must not be used");

    let plain = FakeServer::start(|req, mut stream| {
        Box::pin(async move {
            assert_ne!(req.method, "HEAD");
            let _ = write_response(&mut stream, 200, &[], b"0123456789").await;
        })
    })
    .await;
    let err = client_for(HttpConfig::default(), &plain.base_url())
        .open_media_source(&format!("{}/file", plain.base_url()))
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::RangeNotSupported));
    assert!(!err.is_transient());
}

#[tokio::test]
async fn final_redirect_url_is_reused_and_invalidated_on_retryable_status() {
    for invalid_status in [400u16, 401, 403, 404, 410] {
        let hits = Arc::new(Mutex::new((0usize, 0usize, false))); // base redirect, direct, invalidate_once
        let hits_handler = Arc::clone(&hits);
        let server = FakeServer::start(move |req, mut stream| {
            let hits_handler = Arc::clone(&hits_handler);
            Box::pin(async move {
                enum Action {
                    Redirect,
                    Direct(u16),
                    Missing,
                }
                let action = {
                    let mut h = hits_handler.lock().unwrap();
                    if req.path() == "/file" {
                        h.0 += 1;
                        Action::Redirect
                    } else if req.path() == "/direct" {
                        h.1 += 1;
                        if h.2 {
                            h.2 = false;
                            Action::Direct(invalid_status)
                        } else {
                            Action::Direct(206)
                        }
                    } else {
                        Action::Missing
                    }
                };
                match action {
                    Action::Redirect => {
                        let _ = write_head(&mut stream, 302, &[("Location", "/direct")]).await;
                    }
                    Action::Direct(206) => {
                        if req.header("range") == Some("bytes=0-0") {
                            let _ = write_response(
                                &mut stream,
                                206,
                                &[("Content-Range", "bytes 0-0/4"), ("ETag", "\"e\"")],
                                b"d",
                            )
                            .await;
                        } else {
                            let _ = write_response(
                                &mut stream,
                                206,
                                &[("Content-Range", "bytes 0-3/4"), ("ETag", "\"e\"")],
                                b"data",
                            )
                            .await;
                        }
                    }
                    Action::Direct(status) => {
                        let _ = write_response(&mut stream, status, &[], b"gone").await;
                    }
                    Action::Missing => {
                        let _ = write_response(&mut stream, 404, &[], b"").await;
                    }
                }
            })
        })
        .await;
        let source = open_source(&server, "/file").await;
        assert_eq!(&source.read_at(0, 4).await.unwrap()[..], b"data");
        hits.lock().unwrap().2 = true;
        assert_eq!(&source.read_at(0, 4).await.unwrap()[..], b"data");
        let h = hits.lock().unwrap();
        assert_eq!(h.0, 2, "base should be used for open redirect and fallback");
        assert_eq!(
            h.1, 4,
            "direct should serve probe, read, failed read, retry"
        );
    }
}

#[tokio::test]
async fn status_mapping_timeout_and_unreachable() {
    let server = FakeServer::start(|req, mut stream| {
        Box::pin(async move {
            let path = req.path().to_string();
            if path == "/slow" {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let _ = write_response(&mut stream, 200, &[], b"slow").await;
                return;
            }
            let status: u16 = path.trim_start_matches('/').parse().unwrap_or(500);
            let _ = write_response(&mut stream, status, &[], b"err").await;
        })
    })
    .await;
    let c = client_for(HttpConfig::default(), &server.base_url());
    for (status, transient, check) in [
        (401u16, false, 0),
        (403, false, 1),
        (404, false, 2),
        (410, false, 2),
        (408, true, 3),
        (425, true, 3),
        (429, true, 3),
        (500, true, 3),
        (503, true, 3),
    ] {
        let err = c
            .read_small(&format!("{}/{}", server.base_url(), status), 10)
            .await
            .unwrap_err();
        assert_eq!(err.is_transient(), transient, "status {status}: {err:?}");
        match check {
            0 => assert!(matches!(err, ProtocolError::Unauthorized)),
            1 => assert!(matches!(err, ProtocolError::PermissionDenied(_))),
            2 => assert!(matches!(err, ProtocolError::NotFound(_))),
            _ => assert!(matches!(err, ProtocolError::Transient(_))),
        }
    }
    let slow_client = client_for(
        HttpConfig::default().with_timeout(Duration::from_millis(60)),
        &server.base_url(),
    );
    let err = slow_client
        .read_small(&format!("{}/slow", server.base_url()), 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::Timeout(_)));
    assert!(err.is_transient());

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let err = c
        .read_small(&format!("http://{addr}/x"), 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::Unreachable(_)));
    assert!(err.is_transient());

    let too_large = c
        .read_small(&format!("{}/200", server.base_url()), 2)
        .await
        .unwrap_err();
    assert!(matches!(too_large, ProtocolError::TooLarge(_)));
}

#[tokio::test]
async fn credentials_are_bound_to_client_origin_not_request_url() {
    let seen = Arc::new(Mutex::new(Vec::<Vec<(String, String)>>::new()));
    let seen_handler = Arc::clone(&seen);
    let server = FakeServer::start(move |req, mut stream| {
        seen_handler.lock().unwrap().push(req.headers);
        Box::pin(async move {
            let _ = write_response(&mut stream, 200, &[], b"ok").await;
        })
    })
    .await;
    let no_origin = client(HttpConfig::default().with_auth(Auth::basic("user", "pass")));
    assert_eq!(
        &no_origin
            .read_small(&format!("{}/a", server.base_url()), 10)
            .await
            .unwrap()[..],
        b"ok"
    );
    let other_origin = client_for(
        HttpConfig::default().with_auth(Auth::basic("user", "pass")),
        "http://127.0.0.1:1/",
    );
    assert_eq!(
        &other_origin
            .read_small(&format!("{}/b", server.base_url()), 10)
            .await
            .unwrap()[..],
        b"ok"
    );
    for headers in seen.lock().unwrap().iter() {
        assert!(headers
            .iter()
            .all(|(name, _)| !name.eq_ignore_ascii_case("authorization")));
    }
}

#[tokio::test]
async fn non_ascii_basic_and_digest_credentials_work() {
    use base64::Engine;
    let expected_basic =
        base64::engine::general_purpose::STANDARD.encode("中文用户:密码".as_bytes());
    let server = FakeServer::start(move |req, mut stream| {
        let expected_basic = expected_basic.clone();
        Box::pin(async move {
            if req.path() == "/basic" {
                if req.header("authorization") == Some(&format!("Basic {expected_basic}")) {
                    let _ = write_response(&mut stream, 200, &[], b"basic-ok").await;
                } else {
                    let _ = write_head(
                        &mut stream,
                        401,
                        &[("WWW-Authenticate", "Basic realm=\"x\"")],
                    )
                    .await;
                }
                return;
            }
            if let Some(header) = req
                .header("authorization")
                .filter(|value| value.starts_with("Digest "))
            {
                let realm = digest_param(header, "realm").unwrap_or_default();
                let username = digest_param(header, "username").unwrap_or_default();
                let uri = digest_param(header, "uri").unwrap_or_default();
                let nonce = digest_param(header, "nonce").unwrap_or_default();
                let nc = digest_param(header, "nc").unwrap_or_default();
                let cnonce = digest_param(header, "cnonce").unwrap_or_default();
                let response = digest_param(header, "response").unwrap_or_default();
                let expected = expected_digest(
                    "MD5",
                    &req.method,
                    &uri,
                    "中文用户",
                    "密码",
                    "中文域",
                    &nonce,
                    &nc,
                    &cnonce,
                );
                if realm == "中文域"
                    && username == "中文用户"
                    && nonce == "n1"
                    && uri == req.target
                    && response == expected
                {
                    let _ = write_response(&mut stream, 200, &[], b"digest-ok").await;
                    return;
                }
            }
            let challenge = "Digest realm=\"中文域\", nonce=\"n1\", algorithm=MD5, qop=\"auth\"";
            let _ = write_head(&mut stream, 401, &[("WWW-Authenticate", challenge)]).await;
        })
    })
    .await;
    let basic_origin = format!("{}/", server.base_url());
    let basic = client_for(
        HttpConfig::default().with_auth(Auth::basic("中文用户", "密码")),
        &basic_origin,
    );
    assert_eq!(
        &basic
            .read_small(&format!("{}/basic", server.base_url()), 20)
            .await
            .unwrap()[..],
        b"basic-ok"
    );
    let digest = client_for(
        HttpConfig::default().with_auth(Auth::digest("中文用户", "密码")),
        &basic_origin,
    );
    assert_eq!(
        &digest
            .read_small(&format!("{}/digest", server.base_url()), 20)
            .await
            .unwrap()[..],
        b"digest-ok"
    );
}

#[tokio::test]
async fn digest_md5_sess_without_qop_sends_cnonce() {
    let server = FakeServer::start(move |req, mut stream| {
        Box::pin(async move {
            if let Some(header) = req
                .header("authorization")
                .filter(|value| value.starts_with("Digest "))
            {
                let cnonce = digest_param(header, "cnonce").unwrap_or_default();
                let nonce = digest_param(header, "nonce").unwrap_or_default();
                let uri = digest_param(header, "uri").unwrap_or_default();
                let response = digest_param(header, "response").unwrap_or_default();
                let ha1_initial = md5_hex(b"user:test:pass");
                let ha1 = md5_hex(format!("{ha1_initial}:{nonce}:{cnonce}").as_bytes());
                let ha2 = md5_hex(format!("{}:{uri}", req.method).as_bytes());
                let expected = md5_hex(format!("{ha1}:{nonce}:{ha2}").as_bytes());
                if !cnonce.is_empty() && nonce == "n1" && response == expected {
                    let _ = write_response(&mut stream, 200, &[], b"sess-ok").await;
                    return;
                }
            }
            let challenge = "Digest realm=\"test\", nonce=\"n1\", algorithm=MD5-sess";
            let _ = write_head(&mut stream, 401, &[("WWW-Authenticate", challenge)]).await;
        })
    })
    .await;
    let c = client_for(
        HttpConfig::default().with_auth(Auth::digest("user", "pass")),
        &server.base_url(),
    );
    assert_eq!(
        &c.read_small(&format!("{}/sess", server.base_url()), 20)
            .await
            .unwrap()[..],
        b"sess-ok"
    );
}

#[tokio::test]
async fn invalid_request_header_is_non_retryable_invalid_response() {
    let server = FakeServer::start(|_req, mut stream| {
        Box::pin(async move {
            let _ = write_response(&mut stream, 200, &[], b"ok").await;
        })
    })
    .await;
    let c = client_for(
        HttpConfig::default().with_auth(Auth::headers(vec![(
            "X-Bad".to_string(),
            "line\nbreak".to_string(),
        )])),
        &server.base_url(),
    );
    let err = c
        .read_small(&format!("{}/x", server.base_url()), 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::InvalidResponse(_)), "{err:?}");
    assert!(!err.is_transient());
}

#[tokio::test]
async fn open_empty_file_from_416_and_reject_nonzero_416() {
    let server = FakeServer::start(|req, mut stream| {
        Box::pin(async move {
            if req.path() == "/empty" {
                let _ = write_response(
                    &mut stream,
                    416,
                    &[
                        ("Content-Range", "bytes */0"),
                        ("Content-Type", "text/plain"),
                    ],
                    b"",
                )
                .await;
            } else {
                let _ =
                    write_response(&mut stream, 416, &[("Content-Range", "bytes */5")], b"").await;
            }
        })
    })
    .await;
    let c = client_for(HttpConfig::default(), &server.base_url());
    let source = c
        .open_media_source(&format!("{}/empty", server.base_url()))
        .await
        .unwrap();
    assert_eq!(source.content_length(), 0);
    assert_eq!(source.content_type(), "text/plain");
    assert!(source.read_at(0, 10).await.unwrap().is_empty());
    let err = c
        .open_media_source(&format!("{}/nonempty", server.base_url()))
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::InvalidRange));
}

#[tokio::test]
async fn cached_direct_url_timeout_clears_cache_and_retries_base() {
    #[derive(Default)]
    struct State {
        base_hits: usize,
        slow_once: bool,
    }
    let state = Arc::new(Mutex::new(State::default()));
    let state_handler = Arc::clone(&state);
    let server = FakeServer::start(move |req, mut stream| {
        let state = Arc::clone(&state_handler);
        Box::pin(async move {
            if req.path() == "/file" {
                state.lock().unwrap().base_hits += 1;
                let _ = write_head(&mut stream, 302, &[("Location", "/direct")]).await;
                return;
            }
            if req.header("range") == Some("bytes=0-0") {
                let _ = write_response(
                    &mut stream,
                    206,
                    &[("Content-Range", "bytes 0-0/4"), ("ETag", "\"e\"")],
                    b"d",
                )
                .await;
                return;
            }
            let slow = {
                let mut st = state.lock().unwrap();
                if st.slow_once {
                    st.slow_once = false;
                    true
                } else {
                    false
                }
            };
            if slow {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            let _ = write_response(
                &mut stream,
                206,
                &[("Content-Range", "bytes 0-3/4"), ("ETag", "\"e\"")],
                b"data",
            )
            .await;
        })
    })
    .await;
    let c = client_for(
        HttpConfig::default().with_timeout(Duration::from_millis(80)),
        &server.base_url(),
    );
    let source = c
        .open_media_source(&format!("{}/file", server.base_url()))
        .await
        .unwrap();
    assert_eq!(&source.read_at(0, 4).await.unwrap()[..], b"data");
    state.lock().unwrap().slow_once = true;
    assert_eq!(&source.read_at(0, 4).await.unwrap()[..], b"data");
    assert_eq!(state.lock().unwrap().base_hits, 2);
}

#[tokio::test(start_paused = true)]
async fn read_small_has_30_second_overall_deadline() {
    let server = FakeServer::start(|_req, stream| {
        Box::pin(async move {
            let _hold = stream;
            std::future::pending::<()>().await
        })
    })
    .await;
    let c = client_for(
        HttpConfig::default().with_timeout(Duration::from_secs(60)),
        &server.base_url(),
    );
    let err = c
        .read_small(&format!("{}/slow", server.base_url()), 10)
        .await
        .unwrap_err();
    assert!(
        matches!(err, ProtocolError::Timeout(d) if d == Duration::from_secs(30)),
        "{err:?}"
    );
}

#[tokio::test]
async fn location_header_with_raw_utf8_is_followed() {
    let targets = Arc::new(Mutex::new(Vec::<String>::new()));
    let targets_handler = Arc::clone(&targets);
    let server = FakeServer::start(move |req, mut stream| {
        let targets = Arc::clone(&targets_handler);
        Box::pin(async move {
            targets.lock().unwrap().push(req.target.clone());
            if req.path() == "/start" {
                let _ = write_head(&mut stream, 302, &[("Location", "/中文/文件.txt")]).await;
            } else {
                let _ = write_response(&mut stream, 200, &[], b"ok").await;
            }
        })
    })
    .await;
    let c = client_for(HttpConfig::default(), &server.base_url());
    let body = c
        .read_small(&format!("{}/start", server.base_url()), 10)
        .await
        .unwrap();
    assert_eq!(&body[..], b"ok");
    let targets = targets.lock().unwrap();
    assert_eq!(targets.len(), 2);
    assert_ne!(targets[1], "/start");
    assert!(
        targets[1].contains("%E4%B8%AD") && targets[1].contains("%E6%96%87"),
        "unexpected redirected target: {:?}",
        targets[1]
    );
}
