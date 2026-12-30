use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use velox_model::library::{SourceInput, SourceKind};
use velox_protocol::{Auth, WebDavFileSystem};
use velox_scan::{scan_source, ScanOptions, ScanOutcome};
use velox_storage::VeloxDatabase;

#[derive(Clone)]
struct Entry {
    name: String,
    is_dir: bool,
    size: u64,
    etag: String,
}

fn file(name: &str, size: u64, etag: &str) -> Entry {
    Entry {
        name: name.to_string(),
        is_dir: false,
        size,
        etag: etag.to_string(),
    }
}

fn dir(name: &str) -> Entry {
    Entry {
        name: name.to_string(),
        is_dir: true,
        size: 0,
        etag: String::new(),
    }
}

fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            out.push(ch);
        } else {
            out.push('%');
            out.push_str(&format!("{:02X}", byte));
        }
    }
    out
}

fn percent_decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn render_folder(relative: &str, entries: &[Entry]) -> String {
    let mut prefix = String::from("/dav/");
    if !relative.is_empty() {
        let encoded: Vec<String> = relative.split('/').map(percent_encode_segment).collect();
        prefix.push_str(&encoded.join("/"));
        prefix.push('/');
    }
    let mut body =
        String::from(r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:">"#);
    body.push_str(&format!(
        r#"<d:response><d:href>{prefix}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
    ));
    for entry in entries {
        let mut href = format!("{prefix}{}", percent_encode_segment(&entry.name));
        if entry.is_dir {
            let props = r#"<d:resourcetype><d:collection/></d:resourcetype>"#;
            href.push('/');
            body.push_str(&format!(
                r#"<d:response><d:href>{href}</d:href><d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
            ));
        } else {
            let props = format!(
                r#"<d:resourcetype/><d:getcontentlength>{}</d:getcontentlength><d:getetag>"{}"</d:getetag>"#,
                entry.size, entry.etag
            );
            body.push_str(&format!(
                r#"<d:response><d:href>{href}</d:href><d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
            ));
        }
    }
    body.push_str("</d:multistatus>");
    body
}

async fn handle_connection(mut stream: TcpStream, folders: Arc<HashMap<String, Vec<Entry>>>) {
    let mut buffer = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        match stream.read(&mut temp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buffer.extend_from_slice(&temp[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let Some(request_line) = lines.next() else {
        return;
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let header_bytes = header_end + 4;
    let mut read_body = buffer.len() - header_bytes;
    while read_body < content_length {
        match stream.read(&mut temp).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                read_body += n;
            }
        }
    }
    let path = target.split('?').next().unwrap_or(target);
    let relative_raw = path.strip_prefix("/dav/").unwrap_or("");
    let relative = percent_decode(relative_raw.trim_end_matches('/'));
    let response = if method == "PROPFIND" {
        match folders.get(&relative) {
            Some(entries) => {
                let body = render_folder(&relative, entries);
                format!(
                    "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
            }
            None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_string(),
        }
    } else {
        "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_string()
    };
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn start_server(folders: HashMap<String, Vec<Entry>>) -> (String, CancellationToken) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let folders = Arc::new(folders);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let folders = Arc::clone(&folders);
                    tokio::spawn(handle_connection(stream, folders));
                }
            }
        }
    });
    (format!("http://{addr}/dav/"), cancel)
}

#[tokio::test]
async fn webdav_full_scan_then_rescan_is_unchanged_and_keeps_revision() {
    let mut folders = HashMap::new();
    folders.insert(
        String::new(),
        vec![
            dir("Movies"),
            file("电影.mkv", 100, "root-video"),
            file("电影.srt", 10, "root-sub"),
        ],
    );
    folders.insert(
        "Movies".to_string(),
        vec![
            file("clip.mp4", 100, "clip-v1"),
            file("extra.nfo", 12, "nfo-v1"),
        ],
    );
    let (base_url, cancel) = start_server(folders).await;
    let db = Arc::new(VeloxDatabase::open(":memory:").expect("open db"));
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Webdav,
            name: "webdav".to_string(),
            address: base_url.clone(),
            options: String::new(),
            credential_ref: None,
        })
        .expect("create source")
        .id;
    let fs = Arc::new(WebDavFileSystem::new(&base_url, Auth::none()).expect("webdav fs"));
    let options = ScanOptions {
        min_video_bytes: 1,
        retry_base_delay: Duration::ZERO,
        retry_max_delay: Duration::ZERO,
        ..Default::default()
    };
    let first = scan_source(
        fs.clone(),
        db.clone(),
        source,
        "",
        options.clone(),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("first scan");
    assert_eq!(first.outcome, ScanOutcome::Completed);
    assert_eq!(first.files_new, 2);
    assert_eq!(first.files_changed, 0);
    let root_files: Vec<String> = db
        .list_folder(source, "")
        .unwrap()
        .into_iter()
        .map(|file| file.locator)
        .collect();
    assert_eq!(root_files, vec!["电影.mkv"]);
    let movie_files: Vec<String> = db
        .list_folder(source, "Movies")
        .unwrap()
        .into_iter()
        .map(|file| file.locator)
        .collect();
    assert_eq!(movie_files, vec!["Movies/clip.mp4"]);
    let root_attachments = db.get_folder_attachments(source, "").unwrap();
    assert_eq!(root_attachments.len(), 1);
    assert_eq!(root_attachments[0].name, "电影.srt");
    let movie_attachments = db.get_folder_attachments(source, "Movies").unwrap();
    assert_eq!(movie_attachments.len(), 1);
    assert_eq!(movie_attachments[0].name, "extra.nfo");
    let revision_after_first = db.get_library_page(&Default::default()).unwrap().revision;

    let second = scan_source(
        fs,
        db.clone(),
        source,
        "",
        options,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("second scan");
    assert_eq!(second.outcome, ScanOutcome::Completed);
    assert_eq!(second.files_new, 0);
    assert_eq!(second.files_changed, 0);
    assert_eq!(second.files_unchanged, 2);
    assert_eq!(second.files_moved, 0);
    assert_eq!(second.files_marked_missing, 0);
    let revision_after_second = db.get_library_page(&Default::default()).unwrap().revision;
    assert_eq!(revision_after_second, revision_after_first);
    cancel.cancel();
}
