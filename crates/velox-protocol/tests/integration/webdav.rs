use crate::common;

use common::{write_head, write_response, FakeServer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;
use tokio::time::timeout;
use velox_protocol::{Auth, EntryKind, FileSystem, ProtocolError, WebDavFileSystem};

const BASE_PATH: &str = "/remote.php/dav/files/User/";

async fn xml_server(body: String, depth_checked: bool) -> FakeServer {
    let body = Arc::new(body);
    let depth_checked = Arc::new(AtomicBool::new(!depth_checked));
    FakeServer::start(move |req, mut stream| {
        let body = Arc::clone(&body);
        let depth_checked = Arc::clone(&depth_checked);
        Box::pin(async move {
            if req.method != "PROPFIND" {
                let _ = write_response(&mut stream, 405, &[], b"").await;
                return;
            }
            if req.header("depth").is_some() {
                depth_checked.store(true, Ordering::SeqCst);
            }
            let _ = write_response(
                &mut stream,
                207,
                &[("Content-Type", "application/xml; charset=utf-8")],
                body.as_bytes(),
            )
            .await;
        })
    })
    .await
}

#[tokio::test]
async fn list_parses_namespaces_href_variants_propstat_and_skips_bad_entries() {
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:" xmlns:z="urn:other">
<d:response><d:href>{BASE_PATH}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<z:response>
  <z:href>{BASE_PATH}Movie%20Name.MKV</z:href>
  <z:propstat><z:prop><z:resourcetype/><z:getcontentlength>123</z:getcontentlength></z:prop><z:status>HTTP/1.1 200 OK</z:status></z:propstat>
</z:response>
<d:response><d:href>http://example.invalid{BASE_PATH}Sub%20Dir</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>{BASE_PATH}%e4%b8%ad%e6%96%87.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>7</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>{BASE_PATH}plain space 中文.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>rel%20file.srt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>3</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>{BASE_PATH}&foo;.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response>
  <d:href>{BASE_PATH}multi.txt</d:href>
  <d:propstat><d:prop><d:getcontentlength>999</d:getcontentlength></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
  <d:propstat><d:prop><d:resourcetype/><d:getcontentlength>42</d:getcontentlength><d:getlastmodified>Sun, 06 Nov 1994 08:49:37 GMT</d:getlastmodified><d:getetag>"e1"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
</d:response>
<d:response><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>{BASE_PATH}..%2Fescape</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#
    );
    let server = xml_server(body, true).await;
    let fs =
        WebDavFileSystem::new(&format!("{}{BASE_PATH}", server.base_url()), Auth::none()).unwrap();
    let mut listing = fs.list("").await.unwrap();
    let mut entries = Vec::new();
    while let Some(batch) = listing.next_batch().await {
        entries.extend(batch.unwrap());
    }
    assert_eq!(listing.skipped(), 2);
    assert_eq!(entries.len(), 7);
    let movie = entries.iter().find(|e| e.name == "Movie Name.MKV").unwrap();
    assert_eq!(movie.path, "Movie Name.MKV");
    assert_eq!(movie.kind, EntryKind::File);
    assert_eq!(movie.size, Some(123));
    assert_eq!(movie.modified, None);
    assert_eq!(movie.etag, None);
    assert_eq!(movie.hidden, None);
    let sub = entries.iter().find(|e| e.name == "Sub Dir").unwrap();
    assert_eq!(sub.kind, EntryKind::Directory);
    assert_eq!(sub.size, None);
    assert!(entries.iter().any(|e| e.name == "中文.txt"));
    assert!(entries.iter().any(|e| e.name == "plain space 中文.txt"));
    assert!(entries
        .iter()
        .any(|e| e.name == "rel file.srt" && e.path == "rel file.srt"));
    assert!(entries.iter().any(|e| e.name == "&foo;.txt"));
    let multi = entries.iter().find(|e| e.name == "multi.txt").unwrap();
    assert_eq!(multi.size, Some(42));
    assert_eq!(multi.etag.as_deref(), Some("\"e1\""));
    assert!(multi.modified.is_some());

    for bad in ["../x", "/abs", "a//b", "a/./b", "a\\b"] {
        let err = fs.list(bad).await.err().unwrap();
        assert!(matches!(err, ProtocolError::InvalidPath(_)), "{bad}");
    }
}

#[tokio::test]
async fn stat_read_small_and_open_use_expected_requests() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<(String, String, String)>::new()));
    let seen_handler = Arc::clone(&seen);
    let server = FakeServer::start(move |req, mut stream| {
        let seen_handler = Arc::clone(&seen_handler);
        Box::pin(async move {
            seen_handler.lock().unwrap().push((
                req.method.clone(),
                req.target.clone(),
                req.header("depth").unwrap_or("").to_string(),
            ));
            if req.path().ends_with("/dir/file.txt") && req.method == "PROPFIND" {
                let body = format!(
                    r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>{BASE_PATH}dir/file.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>12</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#
                );
                let _ = write_response(&mut stream, 207, &[], body.as_bytes()).await;
            } else if req.method == "HEAD" {
                let _ = write_response(
                    &mut stream,
                    200,
                    &[("Content-Length", "12"), ("ETag", "\"x\""), ("Content-Type", "text/plain")],
                    b"",
                )
                .await;
            } else if req.method == "GET" && req.header("range").is_some() {
                let range = req.header("range").unwrap();
                let (start, end) = range
                    .trim_start_matches("bytes=")
                    .split_once('-')
                    .map(|(a, b)| (a.parse::<u64>().unwrap(), b.parse::<u64>().unwrap()))
                    .unwrap();
                let data = b"hello webdav";
                let _ = write_response(
                    &mut stream,
                    206,
                    &[
                        ("Content-Range", &format!("bytes {start}-{end}/12")),
                        ("Content-Type", "text/plain"),
                        ("ETag", "\"x\""),
                    ],
                    &data[start as usize..=end as usize],
                )
                .await;
            } else if req.method == "GET" {
                if req.path().ends_with("/small.nfo") {
                    let _ = write_response(&mut stream, 200, &[], b"nfo").await;
                } else {
                    let _ = write_response(&mut stream, 404, &[], b"").await;
                }
            } else {
                let _ = write_response(&mut stream, 404, &[], b"").await;
            }
        })
    })
    .await;
    let fs =
        WebDavFileSystem::new(&format!("{}{BASE_PATH}", server.base_url()), Auth::none()).unwrap();
    let entry = fs.stat("dir/file.txt").await.unwrap();
    assert_eq!(entry.path, "dir/file.txt");
    assert_eq!(entry.name, "file.txt");
    assert_eq!(entry.size, Some(12));
    assert_eq!(&fs.read_small("small.nfo", 10).await.unwrap()[..], b"nfo");
    assert!(matches!(
        fs.read_small("small.nfo", 2).await,
        Err(ProtocolError::TooLarge(_))
    ));
    let source = fs.open("dir/file.txt").await.unwrap();
    assert_eq!(source.content_length(), 12);
    assert_eq!(source.content_type(), "text/plain");
    assert_eq!(&source.read_at(6, 6).await.unwrap()[..], b"webdav");
    let requests = seen.lock().unwrap();
    assert!(requests
        .iter()
        .any(|(m, t, d)| m == "PROPFIND" && t.contains("dir/file.txt") && d == "0"));
    assert!(requests
        .iter()
        .any(|(m, t, _)| m == "GET" && t.contains("small.nfo")));
    assert!(
        requests.iter().all(|(m, _, _)| m != "HEAD"),
        "open must not use HEAD: {requests:?}"
    );
}

#[tokio::test]
async fn check_distinguishes_not_webdav_and_http_errors() {
    let server = FakeServer::start(|req, mut stream| {
        Box::pin(async move {
            match req.path() {
                "/ok/" => {
                    let body = r#"<d:multistatus xmlns:d="DAV:"/>"#;
                    let _ = write_response(&mut stream, 207, &[], body.as_bytes()).await;
                }
                "/html/" => {
                    let _ = write_response(
                        &mut stream,
                        200,
                        &[("Content-Type", "text/html")],
                        b"<html></html>",
                    )
                    .await;
                }
                "/405/" => {
                    let _ = write_response(&mut stream, 405, &[], b"").await;
                }
                "/501/" => {
                    let _ = write_response(&mut stream, 501, &[], b"").await;
                }
                "/401/" => {
                    let _ = write_response(&mut stream, 401, &[], b"").await;
                }
                "/403/" => {
                    let _ = write_response(&mut stream, 403, &[], b"").await;
                }
                "/404/" => {
                    let _ = write_response(&mut stream, 404, &[], b"").await;
                }
                _ => {
                    let _ = write_response(&mut stream, 503, &[], b"").await;
                }
            }
        })
    })
    .await;
    let base = server.base_url();
    WebDavFileSystem::new(&format!("{base}/ok/"), Auth::none())
        .unwrap()
        .check()
        .await
        .unwrap();
    for path in ["/html/", "/405/", "/501/"] {
        let err = WebDavFileSystem::new(&format!("{base}{path}"), Auth::none())
            .unwrap()
            .check()
            .await
            .unwrap_err();
        assert!(
            matches!(err, ProtocolError::NotSupportedServer(_)),
            "{path}: {err:?}"
        );
    }
    let err = WebDavFileSystem::new(&format!("{base}/401/"), Auth::none())
        .unwrap()
        .check()
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::Unauthorized));
    let err = WebDavFileSystem::new(&format!("{base}/403/"), Auth::none())
        .unwrap()
        .check()
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::PermissionDenied(_)));
    let err = WebDavFileSystem::new(&format!("{base}/404/"), Auth::none())
        .unwrap()
        .check()
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::NotFound(_)));
    let err = WebDavFileSystem::new(&format!("{base}/503/"), Auth::none())
        .unwrap()
        .check()
        .await
        .unwrap_err();
    assert!(matches!(err, ProtocolError::Transient(_)));
}

#[tokio::test]
async fn list_is_incremental_and_2000_entries_finish_before_response_end() {
    let gate = Arc::new(Notify::new());
    let finished = Arc::new(AtomicBool::new(false));
    let gate_handler = Arc::clone(&gate);
    let finished_handler = Arc::clone(&finished);
    let server = FakeServer::start(move |req, mut stream| {
        let gate = Arc::clone(&gate_handler);
        let finished = Arc::clone(&finished_handler);
        Box::pin(async move {
            assert_eq!(req.method, "PROPFIND");
            assert_eq!(req.header("depth"), Some("1"));
            let head = "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nConnection: close\r\n\r\n";
            if stream.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            let prefix = format!(
                "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:{BASE_PATH}\">"
            );
            let _ = stream.write_all(prefix.as_bytes()).await;
            let entry = |i: usize| {
                format!(
                    "<d:response><d:href>{BASE_PATH}f{i:04}.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>1</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
                )
            };
            for i in 0..100 {
                if stream.write_all(entry(i).as_bytes()).await.is_err() {
                    return;
                }
            }
            let _ = stream.flush().await;
            gate.notified().await;
            for i in 100..2000 {
                if stream.write_all(entry(i).as_bytes()).await.is_err() {
                    return;
                }
            }
            let _ = stream.write_all(b"</d:multistatus>").await;
            let _ = stream.flush().await;
            finished.store(true, Ordering::SeqCst);
        })
    })
    .await;
    let fs =
        WebDavFileSystem::new(&format!("{}{BASE_PATH}", server.base_url()), Auth::none()).unwrap();
    let started = Instant::now();
    let mut listing = fs.list("").await.unwrap();
    let first_wait = Instant::now();
    let first = timeout(Duration::from_secs(2), listing.next_batch())
        .await
        .expect("first batch timed out")
        .expect("listing ended")
        .unwrap();
    let first_elapsed = first_wait.elapsed();
    assert!(!first.is_empty());
    assert!(
        !finished.load(Ordering::SeqCst),
        "response was fully sent before first batch"
    );
    gate.notify_one();
    let mut count = first.len();
    let mut batches = 1;
    while let Some(batch) = listing.next_batch().await {
        let batch = batch.unwrap();
        assert!(!batch.is_empty());
        count += batch.len();
        batches += 1;
    }
    let total = started.elapsed();
    assert_eq!(count, 2000);
    assert_eq!(listing.skipped(), 0);
    eprintln!(
        "2000-entry WebDAV list: first batch {} entries in {:?}, total {:?}, {} batches",
        first.len(),
        first_elapsed,
        total,
        batches
    );
}

#[tokio::test]
async fn dropping_listing_stops_request() {
    let closed = Arc::new(AtomicBool::new(false));
    let closed_handler = Arc::clone(&closed);
    let server = FakeServer::start(move |_req, mut stream| {
        let closed = Arc::clone(&closed_handler);
        Box::pin(async move {
            let head = "HTTP/1.1 207 Multi-Status\r\nConnection: close\r\n\r\n<d:multistatus xmlns:d=\"DAV:\">";
            if stream.write_all(head.as_bytes()).await.is_err() {
                closed.store(true, Ordering::SeqCst);
                return;
            }
            let prefix = format!("<d:response><d:href>{BASE_PATH}f");
            let suffix = "</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>";
            for i in 0..100 {
                let entry = format!("{prefix}{i}.txt{suffix}");
                if stream.write_all(entry.as_bytes()).await.is_err() {
                    closed.store(true, Ordering::SeqCst);
                    return;
                }
            }
            let _ = stream.flush().await;
            let padding = vec![b' '; 4096];
            loop {
                if stream.write_all(&padding).await.is_err() || stream.flush().await.is_err() {
                    closed.store(true, Ordering::SeqCst);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    })
    .await;
    let fs =
        WebDavFileSystem::new(&format!("{}{BASE_PATH}", server.base_url()), Auth::none()).unwrap();
    let mut listing = fs.list("").await.unwrap();
    let first = timeout(Duration::from_secs(2), listing.next_batch())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!first.is_empty());
    drop(listing);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !closed.load(Ordering::SeqCst) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        closed.load(Ordering::SeqCst),
        "server connection was not closed after dropping listing"
    );
}

#[tokio::test]
async fn response_byte_and_entry_limits_are_enforced() {
    let byte_server = FakeServer::start(|_req, mut stream| {
        Box::pin(async move {
            if stream
                .write_all(b"HTTP/1.1 207 Multi-Status\r\nConnection: close\r\n\r\n")
                .await
                .is_err()
            {
                return;
            }
            let chunk = vec![b' '; 256 * 1024];
            for _ in 0..270 {
                if stream.write_all(&chunk).await.is_err() {
                    return;
                }
            }
        })
    })
    .await;
    let fs = WebDavFileSystem::new(
        &format!("{}{BASE_PATH}", byte_server.base_url()),
        Auth::none(),
    )
    .unwrap();
    let mut listing = fs.list("").await.unwrap();
    let mut byte_err = None;
    while let Some(batch) = listing.next_batch().await {
        match batch {
            Ok(_) => {}
            Err(err) => {
                byte_err = Some(err);
                break;
            }
        }
    }
    assert!(matches!(byte_err, Some(ProtocolError::TooLarge(_))));

    let entry_server = FakeServer::start(|_req, mut stream| {
        Box::pin(async move {
            if stream
                .write_all(b"HTTP/1.1 207 Multi-Status\r\nConnection: close\r\n\r\n<d:multistatus xmlns:d=\"DAV:\">")
                .await
                .is_err()
            {
                return;
            }
            let batch = "<d:response/>".repeat(1000);
            for _ in 0..101 {
                if stream.write_all(batch.as_bytes()).await.is_err() {
                    return;
                }
            }
            let _ = stream.write_all(b"</d:multistatus>").await;
        })
    })
    .await;
    let fs = WebDavFileSystem::new(
        &format!("{}{BASE_PATH}", entry_server.base_url()),
        Auth::none(),
    )
    .unwrap();
    let mut listing = fs.list("").await.unwrap();
    let mut entry_err = None;
    while let Some(batch) = listing.next_batch().await {
        match batch {
            Ok(_) => {}
            Err(err) => {
                entry_err = Some(err);
                break;
            }
        }
    }
    assert!(matches!(entry_err, Some(ProtocolError::TooLarge(_))));
}

#[tokio::test]
async fn propfind_redirect_keeps_method_body_and_strips_auth_cross_origin() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<(
        String,
        String,
        Vec<u8>,
        Vec<(String, String)>,
    )>::new()));
    let seen_handler = Arc::clone(&seen);
    let target = FakeServer::start(move |req, mut stream| {
        let seen_handler = Arc::clone(&seen_handler);
        Box::pin(async move {
            seen_handler.lock().unwrap().push((
                req.method.clone(),
                req.target.clone(),
                req.body.clone(),
                req.headers.clone(),
            ));
            let body = r#"<d:multistatus xmlns:d="DAV:"/>"#;
            let _ = write_response(&mut stream, 207, &[], body.as_bytes()).await;
        })
    })
    .await;
    let target_url = format!("{}/dav/", target.base_url());
    let first = FakeServer::start(move |req, mut stream| {
        let target_url = target_url.clone();
        Box::pin(async move {
            assert_eq!(req.method, "PROPFIND");
            assert!(req.header("authorization").is_some());
            assert_eq!(req.header("x-custom"), Some("yes"));
            let _ = write_head(&mut stream, 307, &[("Location", &target_url)]).await;
        })
    })
    .await;
    let fs = WebDavFileSystem::new(
        &format!("{}/dav/", first.base_url()),
        Auth::headers(vec![
            (
                "Authorization".to_string(),
                "Basic dXNlcjpwYXNz".to_string(),
            ),
            ("X-Custom".to_string(), "yes".to_string()),
        ]),
    )
    .unwrap();
    fs.check().await.unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "PROPFIND");
    assert!(seen[0]
        .2
        .windows(9)
        .any(|w| w == b"<d:propfind" || w == b"<d:propfi"));
    for (name, _) in &seen[0].3 {
        assert!(
            !name.eq_ignore_ascii_case("authorization"),
            "cross-origin Authorization leaked"
        );
        assert!(
            !name.eq_ignore_ascii_case("x-custom"),
            "cross-origin custom header leaked"
        );
    }
    assert!(first.base_url().starts_with("http://"));
}

async fn collect_listing(xml: String, base_suffix: &str) -> (Vec<String>, u64) {
    let server = xml_server(xml, true).await;
    let fs = WebDavFileSystem::new(
        &format!("{}{}", server.base_url(), base_suffix),
        Auth::none(),
    )
    .unwrap();
    let mut listing = fs.list("").await.unwrap();
    let mut paths = Vec::new();
    let mut result: Result<(), ProtocolError> = Ok(());
    while let Some(batch) = listing.next_batch().await {
        match batch {
            Ok(entries) => paths.extend(entries.into_iter().map(|e| e.path)),
            Err(err) => {
                result = Err(err);
                break;
            }
        }
    }
    let skipped = listing.skipped();
    drop(server);
    result.unwrap();
    (paths, skipped)
}

#[tokio::test]
async fn webdav_path_prefix_variants_and_invalid_entries() {
    let extra = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/proxy/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/Movie%20A.mkv</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>9</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/Sub/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/Sub/deep.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/bad%2Fname</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/notfound</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:status>HTTP/1.1 404 Not Found</d:status></d:response>
<d:response><d:href>/proxy/dav/noprop200</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/servererror</d:href><d:status>HTTP/1.1 500 Internal Server Error</d:status><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#.to_string();
    let (paths, skipped) = collect_listing(extra, "/dav/").await;
    assert_eq!(paths, vec!["Movie A.mkv", "Sub"]);
    assert_eq!(skipped, 5);

    let missing = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/a.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/b.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#.to_string();
    let (paths, _) = collect_listing(missing, "/dav/").await;
    assert_eq!(paths, vec!["a.txt", "b.txt"]);

    let child_dir_first = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/proxy/dav/sub/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/a.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/proxy/dav/sub/b.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#.to_string();
    let (paths, skipped) = collect_listing(child_dir_first, "/dav/").await;
    assert_eq!(paths, vec!["sub", "a.txt"]);
    assert_eq!(skipped, 1);

    let full = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>http://nas.internal:5000/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>http://nas.internal:5000/dav/c.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#.to_string();
    let (paths, _) = collect_listing(full, "/dav/").await;
    assert_eq!(paths, vec!["c.txt"]);

    let common_parent = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/x/one.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/x/two.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#.to_string();
    let (paths, _) = collect_listing(common_parent, "/dav/").await;
    assert_eq!(paths, vec!["one.txt", "two.txt"]);

    let no_common = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/x/one.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/y/two.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#.to_string();
    let server = xml_server(no_common, true).await;
    let fs = WebDavFileSystem::new(&format!("{}/dav/", server.base_url()), Auth::none()).unwrap();
    let mut listing = fs.list("").await.unwrap();
    let mut got_err = None;
    while let Some(batch) = listing.next_batch().await {
        if let Err(err) = batch {
            got_err = Some(err);
            break;
        }
    }
    assert!(matches!(got_err, Some(ProtocolError::InvalidResponse(_))));

    let empty = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"/>"#.to_string();
    let server = xml_server(empty, true).await;
    let fs = WebDavFileSystem::new(&format!("{}/dav/", server.base_url()), Auth::none()).unwrap();
    let mut listing = fs.list("").await.unwrap();
    let mut got_err = None;
    while let Some(batch) = listing.next_batch().await {
        if let Err(err) = batch {
            got_err = Some(err);
            break;
        }
    }
    assert!(matches!(got_err, Some(ProtocolError::InvalidResponse(_))));
}

#[tokio::test]
async fn webdav_stat_empty_malformed_date_and_slash_redirect() {
    let server = FakeServer::start(|req, mut stream| {
        Box::pin(async move {
            let xml = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/dav/dir/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/dir/a.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getlastmodified>Mon, 01 Jan 99999999999999999999 99:99:99 GMT</d:getlastmodified></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
            if req.method == "PROPFIND" && req.path() == "/dav/dir" {
                let loc = format!("http://{}/dav/dir/", req.header("host").unwrap_or("127.0.0.1"));
                let _ = write_head(&mut stream, 301, &[("Location", &loc)]).await;
            } else if req.method == "PROPFIND" && req.path() == "/dav/dir/" {
                let _ = write_response(&mut stream, 207, &[], xml.as_bytes()).await;
            } else {
                let _ = write_response(&mut stream, 404, &[], b"").await;
            }
        })
    })
    .await;
    let fs = WebDavFileSystem::new(&format!("{}/dav/", server.base_url()), Auth::none()).unwrap();
    let root = fs.stat("").await.unwrap();
    assert_eq!(root.name, "");
    assert_eq!(root.path, "");
    assert_eq!(root.kind, EntryKind::Directory);

    let dir = fs.stat("dir").await.unwrap();
    assert_eq!(dir.path, "dir");
    assert_eq!(dir.kind, EntryKind::Directory);

    let mut listing = fs.list("dir").await.unwrap();
    let mut entries = Vec::new();
    while let Some(batch) = listing.next_batch().await {
        entries.extend(batch.unwrap());
    }
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "a.txt");
    assert_eq!(entries[0].modified, None);
}

#[tokio::test(start_paused = true)]
async fn check_has_30_second_overall_deadline() {
    let server = FakeServer::start(|_req, stream| {
        Box::pin(async move {
            let _hold = stream;
            std::future::pending::<()>().await
        })
    })
    .await;
    tokio::task::yield_now().await;
    let fs = WebDavFileSystem::with_config(
        &format!("{}/dav/", server.base_url()),
        velox_protocol::HttpConfig::default()
            .with_timeout(Duration::from_secs(60))
            .with_auth(Auth::none()),
    )
    .unwrap();
    let err = fs.check().await.unwrap_err();
    assert!(
        matches!(err, ProtocolError::Timeout(d) if d == Duration::from_secs(30)),
        "{err:?}"
    );
}

#[tokio::test]
async fn webdav_special_character_names_list_and_open() {
    let xml = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/A&amp;B.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/C&#38;D.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/E%26F.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/Hash%23Name.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/Percent%25Name.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/Plus+Name.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/%E4%B8%AD%E6%96%87.txt</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
    let targets = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let targets_handler = Arc::clone(&targets);
    let server = FakeServer::start(move |req, mut stream| {
        let targets = Arc::clone(&targets_handler);
        Box::pin(async move {
            if req.method == "PROPFIND" {
                let _ = write_response(&mut stream, 207, &[], xml.as_bytes()).await;
            } else if req.method == "GET" && req.header("range") == Some("bytes=0-0") {
                targets.lock().unwrap().push(req.target.clone());
                let _ = write_response(
                    &mut stream,
                    206,
                    &[
                        ("Content-Range", "bytes 0-0/4"),
                        ("Content-Type", "application/octet-stream"),
                        ("ETag", "\"k\""),
                    ],
                    b"x",
                )
                .await;
            } else {
                let _ = write_response(&mut stream, 404, &[], b"").await;
            }
        })
    })
    .await;
    let fs = WebDavFileSystem::new(&format!("{}/dav/", server.base_url()), Auth::none()).unwrap();
    let mut listing = fs.list("").await.unwrap();
    let mut entries = Vec::new();
    while let Some(batch) = listing.next_batch().await {
        entries.extend(batch.unwrap());
    }
    assert_eq!(listing.skipped(), 0);
    let mut names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
    names.sort();
    let mut expected = vec![
        "A&B.txt",
        "C&D.txt",
        "E&F.txt",
        "Hash#Name.txt",
        "Percent%Name.txt",
        "Plus+Name.txt",
        "中文.txt",
    ];
    expected.sort();
    assert_eq!(names, expected);
    for entry in &entries {
        assert_eq!(entry.path, entry.name);
        let source = fs.open(&entry.path).await.unwrap();
        assert_eq!(source.content_length(), 4);
    }
    let targets = targets.lock().unwrap().clone();
    assert_eq!(targets.len(), 7);
    for target in [
        "/dav/A&B.txt",
        "/dav/C&D.txt",
        "/dav/E&F.txt",
        "/dav/Hash%23Name.txt",
        "/dav/Percent%25Name.txt",
        "/dav/Plus+Name.txt",
        "/dav/%E4%B8%AD%E6%96%87.txt",
    ] {
        assert!(
            targets.iter().any(|seen| seen == target),
            "missing open target {target}: {targets:?}"
        );
    }
}
