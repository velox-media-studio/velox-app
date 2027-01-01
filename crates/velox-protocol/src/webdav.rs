use crate::error::ProtocolError;
use crate::fs::{path_segments, DirEntries, DirEntry, EntryKind, FileSystem, DEFAULT_LIST_BATCH};
use crate::http::{status_error, Auth, HttpClient, HttpConfig, HttpResponse};
use crate::source::{BoxFuture, MediaSource};
use bytes::Bytes;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::Method;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use url::Url;

const MAX_ENTRIES_PER_DIRECTORY: u64 = 100_000;
const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;
const OVERALL_TIMEOUT: Duration = Duration::from_secs(30);

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop>
<d:resourcetype/><d:getcontentlength/><d:getlastmodified/><d:getetag/>
</d:prop></d:propfind>"#;

const PATH_SEGMENT_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// Read-only WebDAV [`FileSystem`] backend.
///
/// Only listing, stat, small reads, and Range media reads are implemented.
/// Writing, deleting, renaming, copying, and moving are intentionally not
/// implemented.
pub struct WebDavFileSystem {
    client: Arc<HttpClient>,
    base_url: Url,
}

impl std::fmt::Debug for WebDavFileSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebDavFileSystem").finish()
    }
}

impl WebDavFileSystem {
    /// Creates a WebDAV filesystem with the given base URL and authentication.
    pub fn new(base_url: &str, auth: Auth) -> Result<Self, ProtocolError> {
        Self::with_config(base_url, HttpConfig::default().with_auth(auth))
    }

    /// Creates a WebDAV filesystem with a full HTTP configuration.
    pub fn with_config(base_url: &str, config: HttpConfig) -> Result<Self, ProtocolError> {
        let initial = HttpClient::parse_url(base_url)?;
        if initial.query().is_some() || initial.fragment().is_some() {
            return Err(ProtocolError::InvalidUrl(
                "WebDAV base URL must not contain a query or fragment".to_string(),
            ));
        }
        let url = if initial.path().ends_with('/') {
            initial
        } else {
            let mut raw = base_url.to_string();
            raw.push('/');
            HttpClient::parse_url(&raw)?
        };
        let client = HttpClient::new_for_url(config, url.as_str())?;
        Ok(Self {
            client,
            base_url: url,
        })
    }

    /// Underlying HTTP client.
    pub fn client(&self) -> &Arc<HttpClient> {
        &self.client
    }

    /// Canonical base URL used for WebDAV requests.
    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    fn path_url(&self, path: &str, trailing_slash: bool) -> Result<Url, ProtocolError> {
        let segments = path_segments(path)?;
        let mut relative = String::new();
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                relative.push('/');
            }
            relative.push_str(&utf8_percent_encode(segment, PATH_SEGMENT_SET).to_string());
        }
        if trailing_slash && !relative.is_empty() {
            relative.push('/');
        }
        if relative.is_empty() {
            return Ok(self.base_url.clone());
        }
        self.base_url.join(&relative).map_err(|err| {
            ProtocolError::InvalidUrl(format!("could not build WebDAV path URL: {err}"))
        })
    }

    async fn propfind(
        &self,
        url: &Url,
        depth: &'static str,
    ) -> Result<HttpResponse, ProtocolError> {
        let method = Method::from_bytes(b"PROPFIND").expect("PROPFIND is a valid method");
        let headers = vec![
            ("Depth".to_string(), depth.to_string()),
            (
                "Content-Type".to_string(),
                "application/xml; charset=utf-8".to_string(),
            ),
        ];
        let response = self
            .client
            .send_from(
                method,
                url,
                &headers,
                Some(Bytes::from_static(PROPFIND_BODY.as_bytes())),
            )
            .await?;
        let status = response.status();
        if status.as_u16() == 207 {
            return Ok(response);
        }
        if matches!(status.as_u16(), 405 | 501) || status.is_success() {
            return Err(ProtocolError::NotSupportedServer(
                "server does not speak WebDAV PROPFIND".to_string(),
            ));
        }
        Err(status_error(status))
    }

    async fn start_listing(
        &self,
        path: &str,
        depth: &'static str,
        trailing_slash: bool,
    ) -> Result<DirEntries, ProtocolError> {
        let url = self.path_url(path, trailing_slash)?;
        let response = self.propfind(&url, depth).await?;
        let request_url = response.final_url.clone();
        let request_rel = path.to_string();
        let assembler = if depth == "0" {
            Assembler::Stat(StatAssembler::new(request_url, request_rel)?)
        } else {
            Assembler::List(DirectoryAssembler::new(request_url, request_rel)?)
        };
        let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(4);
        let skipped = Arc::new(AtomicU64::new(0));
        let cancel = CancellationToken::new();
        let producer_skipped = Arc::clone(&skipped);
        let producer_cancel = cancel.clone();
        let handle = tokio::spawn(async move {
            let result = parse_stream(
                response,
                assembler,
                &tx,
                &producer_skipped,
                &producer_cancel,
            )
            .await;
            if let Err(err) = result {
                let _ = tx.send(Err(err)).await;
            }
        });
        Ok(DirEntries::new(rx, skipped, handle, cancel))
    }
}

impl FileSystem for WebDavFileSystem {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move { self.start_listing(path, "1", true).await })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move {
            if path.is_empty() {
                return Ok(DirEntry {
                    name: String::new(),
                    path: String::new(),
                    kind: EntryKind::Directory,
                    size: None,
                    modified: None,
                    etag: None,
                    hidden: None,
                    symlink: false,
                });
            }
            let mut listing = self.start_listing(path, "0", false).await?;
            let mut first_error: Option<ProtocolError> = None;
            let mut found: Option<DirEntry> = None;
            while let Some(batch) = listing.next_batch().await {
                match batch {
                    Ok(entries) => {
                        for entry in entries {
                            if found.is_none() {
                                found = Some(entry);
                            }
                        }
                    }
                    Err(err) => {
                        first_error = Some(err);
                        break;
                    }
                }
            }
            if let Some(entry) = found {
                return Ok(entry);
            }
            if let Some(err) = first_error {
                return Err(err);
            }
            Err(ProtocolError::NotFound(path.to_string()))
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            let url = self.path_url(path, false)?;
            let source = self.client.open_media_source(url.as_str()).await?;
            Ok(Arc::new(source) as Arc<dyn MediaSource>)
        })
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            let url = self.path_url(path, false)?;
            self.client.fetch_small(&url, max_bytes).await
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move {
            let url = self.base_url.clone();
            match tokio::time::timeout(OVERALL_TIMEOUT, self.propfind(&url, "0")).await {
                Err(_) => Err(ProtocolError::Timeout(OVERALL_TIMEOUT)),
                Ok(result) => {
                    let _response = result?;
                    Ok(())
                }
            }
        })
    }
}

enum Assembler {
    List(DirectoryAssembler),
    Stat(StatAssembler),
}

impl Assembler {
    fn accept(
        &mut self,
        raw: RawResponse,
        skipped: &Arc<AtomicU64>,
    ) -> Result<Vec<DirEntry>, ProtocolError> {
        match self {
            Assembler::List(assembler) => assembler.accept(raw, skipped),
            Assembler::Stat(assembler) => assembler.accept(raw, skipped),
        }
    }

    fn finish(&self) -> Result<Vec<DirEntry>, ProtocolError> {
        match self {
            Assembler::List(assembler) => assembler.finish(),
            Assembler::Stat(assembler) => assembler.finish(),
        }
    }
}

async fn parse_stream(
    mut response: HttpResponse,
    mut assembler: Assembler,
    tx: &mpsc::Sender<Result<Vec<DirEntry>, ProtocolError>>,
    skipped: &Arc<AtomicU64>,
    cancel: &CancellationToken,
) -> Result<(), ProtocolError> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut scan = ScanState::default();
    let mut total_bytes: u64 = 0;
    loop {
        let chunk = tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            chunk = response.chunk() => chunk?,
        };
        let Some(chunk) = chunk else {
            break;
        };
        total_bytes = total_bytes.saturating_add(chunk.len() as u64);
        if total_bytes > MAX_RESPONSE_BYTES {
            return Err(ProtocolError::TooLarge(format!(
                "WebDAV response exceeded {MAX_RESPONSE_BYTES} bytes"
            )));
        }
        buffer.extend_from_slice(&chunk);
        let entries = process_buffer(&mut buffer, &mut scan, &mut assembler, skipped)?;
        for batch in entries.chunks(DEFAULT_LIST_BATCH) {
            if tx.send(Ok(batch.to_vec())).await.is_err() {
                return Ok(());
            }
        }
    }
    if scan.in_response {
        return Err(ProtocolError::InvalidResponse(
            "truncated WebDAV XML response".to_string(),
        ));
    }
    let tail = assembler.finish()?;
    for batch in tail.chunks(DEFAULT_LIST_BATCH) {
        if tx.send(Ok(batch.to_vec())).await.is_err() {
            return Ok(());
        }
    }
    Ok(())
}

#[derive(Default)]
struct ScanState {
    scan_pos: usize,
    in_response: bool,
    depth: usize,
    response_start: usize,
    entries_seen: u64,
}

struct Tag {
    start: usize,
    end: usize,
    closing: bool,
    self_closing: bool,
    local: String,
}

fn process_buffer(
    buffer: &mut Vec<u8>,
    state: &mut ScanState,
    assembler: &mut Assembler,
    skipped: &Arc<AtomicU64>,
) -> Result<Vec<DirEntry>, ProtocolError> {
    let mut out = Vec::new();
    loop {
        if state.scan_pos >= buffer.len() {
            break;
        }
        if buffer[state.scan_pos] != b'<' {
            match buffer[state.scan_pos..].iter().position(|b| *b == b'<') {
                Some(offset) => state.scan_pos += offset,
                None => {
                    state.scan_pos = buffer.len();
                    break;
                }
            }
            if state.scan_pos >= buffer.len() {
                break;
            }
        }
        let Some(tag) = next_tag(buffer, state.scan_pos) else {
            break;
        };
        if tag.local == "response" {
            if tag.closing {
                if state.in_response {
                    state.depth = state.depth.saturating_sub(1);
                    if state.depth == 0 {
                        state.in_response = false;
                        state.entries_seen += 1;
                        if state.entries_seen > MAX_ENTRIES_PER_DIRECTORY {
                            return Err(ProtocolError::TooLarge(format!(
                                "directory exceeds {MAX_ENTRIES_PER_DIRECTORY} entries"
                            )));
                        }
                        let xml = buffer[state.response_start..tag.end].to_vec();
                        match parse_response(&xml) {
                            Ok(raw) => {
                                for entry in assembler.accept(raw, skipped)? {
                                    out.push(entry);
                                }
                            }
                            Err(()) => {
                                skipped.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            } else if tag.self_closing {
                state.entries_seen += 1;
                if state.entries_seen > MAX_ENTRIES_PER_DIRECTORY {
                    return Err(ProtocolError::TooLarge(format!(
                        "directory exceeds {MAX_ENTRIES_PER_DIRECTORY} entries"
                    )));
                }
                skipped.fetch_add(1, Ordering::Relaxed);
            } else if !state.in_response {
                state.in_response = true;
                state.depth = 1;
                state.response_start = tag.start;
            } else {
                state.depth += 1;
            }
        }
        state.scan_pos = tag.end;
    }
    let drain_to = if state.in_response {
        state.response_start
    } else {
        state.scan_pos
    };
    if drain_to > 0 {
        buffer.drain(..drain_to);
        state.scan_pos = state.scan_pos.saturating_sub(drain_to);
        if state.in_response {
            state.response_start = 0;
        }
    }
    Ok(out)
}

fn next_tag(buffer: &[u8], start: usize) -> Option<Tag> {
    if buffer.get(start) != Some(&b'<') {
        return None;
    }
    if buffer[start..].starts_with(b"<!--") {
        let end = find_bytes(&buffer[start + 4..], b"-->")? + start + 4 + 3;
        return Some(Tag {
            start,
            end,
            closing: false,
            self_closing: false,
            local: String::new(),
        });
    }
    if buffer[start..].starts_with(b"<![CDATA[") {
        let end = find_bytes(&buffer[start + 9..], b"]]>")? + start + 9 + 3;
        return Some(Tag {
            start,
            end,
            closing: false,
            self_closing: false,
            local: String::new(),
        });
    }
    if buffer[start..].starts_with(b"<?") {
        let end = find_bytes(&buffer[start + 2..], b"?>")? + start + 2 + 2;
        return Some(Tag {
            start,
            end,
            closing: false,
            self_closing: false,
            local: String::new(),
        });
    }
    if buffer[start..].starts_with(b"<!") {
        let end = find_bytes(&buffer[start + 2..], b">")? + start + 2 + 1;
        return Some(Tag {
            start,
            end,
            closing: false,
            self_closing: false,
            local: String::new(),
        });
    }
    let mut i = start + 1;
    let mut quote: Option<u8> = None;
    while i < buffer.len() {
        let byte = buffer[i];
        if let Some(q) = quote {
            if byte == q {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'>' {
            break;
        }
        i += 1;
    }
    if i >= buffer.len() {
        return None;
    }
    let tag_end = i + 1;
    let inner = &buffer[start + 1..i];
    let closing = inner.first() == Some(&b'/');
    let inner = if closing { &inner[1..] } else { inner };
    let last_non_space = inner.iter().rposition(|b| !b.is_ascii_whitespace());
    let self_closing =
        last_non_space == Some(inner.len().saturating_sub(1)) && inner.last() == Some(&b'/');
    let inner = if self_closing && !inner.is_empty() {
        &inner[..inner.len() - 1]
    } else {
        inner
    };
    let name_end = inner
        .iter()
        .position(|b| b.is_ascii_whitespace() || *b == b'/')
        .unwrap_or(inner.len());
    let qname = String::from_utf8_lossy(&inner[..name_end]).to_string();
    let local = qname
        .rsplit(':')
        .next()
        .unwrap_or(qname.as_str())
        .to_string();
    Some(Tag {
        start,
        end: tag_end,
        closing,
        self_closing,
        local,
    })
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[derive(Clone, Debug)]
struct RawResponse {
    href: String,
    props: Props,
    response_status: Option<u16>,
    has_200_propstat: bool,
}

fn parse_response(xml: &[u8]) -> Result<RawResponse, ()> {
    let mut reader = Reader::from_reader(xml);
    let mut event_buf = Vec::new();
    let mut href: Option<String> = None;
    let mut capture_href = false;
    let mut capture_text = String::new();
    let mut capture: Capture = Capture::None;
    let mut in_resourcetype = false;
    let mut collection = false;
    let mut in_propstat = false;
    let mut current: Option<PropstatBuilder> = None;
    let mut merged = Props::default();
    let mut has_200_propstat = false;
    let mut response_status: Option<u16> = None;

    loop {
        match reader.read_event_into(&mut event_buf) {
            Err(_) => return Err(()),
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let local = local_name(e.local_name().as_ref());
                match local.as_str() {
                    "href" => {
                        capture_href = true;
                        capture_text.clear();
                    }
                    "propstat" => {
                        in_propstat = true;
                        current = Some(PropstatBuilder::default());
                    }
                    "status" => {
                        capture = Capture::Status;
                        capture_text.clear();
                    }
                    "resourcetype" => {
                        in_resourcetype = true;
                        collection = false;
                    }
                    "collection" => {
                        if in_resourcetype {
                            collection = true;
                        }
                    }
                    "getcontentlength" => {
                        capture = Capture::Length;
                        capture_text.clear();
                    }
                    "getlastmodified" => {
                        capture = Capture::LastModified;
                        capture_text.clear();
                    }
                    "getetag" => {
                        capture = Capture::Etag;
                        capture_text.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let local = local_name(e.local_name().as_ref());
                if local == "resourcetype" {
                    if let Some(builder) = current.as_mut() {
                        builder.props.kind = Some(EntryKind::File);
                    }
                } else if local == "collection" && in_resourcetype {
                    collection = true;
                }
            }
            Ok(Event::Text(e)) => {
                // Entity references arrive as separate `GeneralRef` events.
                let raw = e.decode().map_err(|_| ())?;
                if capture_href || capture != Capture::None {
                    capture_text.push_str(&raw);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                let reference = format!("&{};", e.decode().map_err(|_| ())?);
                if capture_href || capture != Capture::None {
                    capture_text.push_str(&unescape_predefined(&reference));
                }
            }
            Ok(Event::CData(e)) => {
                let raw = std::str::from_utf8(e.as_ref()).map_err(|_| ())?;
                if capture_href || capture != Capture::None {
                    capture_text.push_str(raw);
                }
            }
            Ok(Event::End(e)) => {
                let local = local_name(e.local_name().as_ref());
                match local.as_str() {
                    "href" => {
                        capture_href = false;
                        let value = capture_text.trim().to_string();
                        if !value.is_empty() && href.is_none() {
                            href = Some(value);
                        }
                        capture_text.clear();
                    }
                    "status" => {
                        let code = parse_status_code(&capture_text);
                        if in_propstat {
                            if let Some(builder) = current.as_mut() {
                                builder.status = code;
                            }
                        } else {
                            response_status = code;
                        }
                        capture = Capture::None;
                        capture_text.clear();
                    }
                    "resourcetype" => {
                        in_resourcetype = false;
                        if let Some(builder) = current.as_mut() {
                            builder.props.kind = Some(if collection {
                                EntryKind::Directory
                            } else {
                                EntryKind::File
                            });
                        }
                        collection = false;
                    }
                    "getcontentlength" => {
                        if let Some(builder) = current.as_mut() {
                            builder.props.size = capture_text.trim().parse::<u64>().ok();
                        }
                        capture = Capture::None;
                        capture_text.clear();
                    }
                    "getlastmodified" => {
                        if let Some(builder) = current.as_mut() {
                            builder.props.modified = parse_http_date(capture_text.trim());
                        }
                        capture = Capture::None;
                        capture_text.clear();
                    }
                    "getetag" => {
                        if let Some(builder) = current.as_mut() {
                            let value = capture_text.trim();
                            if !value.is_empty() {
                                builder.props.etag = Some(value.to_string());
                            }
                        }
                        capture = Capture::None;
                        capture_text.clear();
                    }
                    "propstat" => {
                        in_propstat = false;
                        if let Some(builder) = current.take() {
                            if builder.status == Some(200) {
                                has_200_propstat = true;
                                merged.merge(builder.props);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(_) => {}
        }
        event_buf.clear();
    }
    let href = href.ok_or(())?;
    Ok(RawResponse {
        href,
        props: merged,
        response_status,
        has_200_propstat,
    })
}

struct PendingEntry {
    segments: Vec<String>,
    props: Props,
}

struct DirectoryAssembler {
    request_url: Url,
    request_abs: Vec<String>,
    request_rel: String,
    base_abs: Option<Vec<String>>,
    staged: Option<PendingEntry>,
    conflict: bool,
}

impl DirectoryAssembler {
    fn new(request_url: Url, request_rel: String) -> Result<Self, ProtocolError> {
        let request_abs = decode_url_path(&request_url)?;
        Ok(Self {
            request_url,
            request_abs,
            request_rel,
            base_abs: None,
            staged: None,
            conflict: false,
        })
    }

    fn is_directory(props: &Props) -> bool {
        props.kind == Some(EntryKind::Directory)
    }

    fn child_entry(&self, name: &str, props: &Props) -> DirEntry {
        let path = if self.request_rel.is_empty() {
            name.to_string()
        } else {
            format!("{}/{}", self.request_rel, name)
        };
        DirEntry {
            name: name.to_string(),
            path,
            kind: props.kind.unwrap_or(EntryKind::Other),
            size: if props.kind == Some(EntryKind::Directory) {
                None
            } else {
                props.size
            },
            modified: props.modified,
            etag: props.etag.clone(),
            hidden: None,
            symlink: false,
        }
    }

    fn process_with_base(
        &self,
        segments: Vec<String>,
        props: &Props,
        skipped: &Arc<AtomicU64>,
    ) -> Vec<DirEntry> {
        let base = self.base_abs.as_ref().expect("base is determined");
        if segments == *base {
            return Vec::new();
        }
        if parent_segments(&segments).as_deref() == Some(base.as_slice()) {
            let name = segments.last().cloned().unwrap_or_default();
            return vec![self.child_entry(&name, props)];
        }
        skipped.fetch_add(1, Ordering::Relaxed);
        Vec::new()
    }

    fn accept(
        &mut self,
        raw: RawResponse,
        skipped: &Arc<AtomicU64>,
    ) -> Result<Vec<DirEntry>, ProtocolError> {
        if raw
            .response_status
            .is_some_and(|status| !(200..300).contains(&status))
            || !raw.has_200_propstat
        {
            skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(Vec::new());
        }
        let segments = match decode_href(&self.request_url, &raw.href) {
            Ok(segments) => segments,
            Err(()) => {
                skipped.fetch_add(1, Ordering::Relaxed);
                return Ok(Vec::new());
            }
        };

        if segments == self.request_abs {
            self.base_abs = Some(segments);
            let mut out = Vec::new();
            if let Some(staged) = self.staged.take() {
                out.extend(self.process_with_base(staged.segments, &staged.props, skipped));
            }
            return Ok(out);
        }

        if self.base_abs.is_some() {
            return Ok(self.process_with_base(segments, &raw.props, skipped));
        }

        let Some(staged) = self.staged.as_ref() else {
            self.staged = Some(PendingEntry {
                segments,
                props: raw.props,
            });
            return Ok(Vec::new());
        };
        let e1_segments = staged.segments.clone();
        let e1_is_dir = Self::is_directory(&staged.props);
        let e1_parent = parent_segments(&e1_segments);
        let e2_parent = parent_segments(&segments);

        if e2_parent.as_deref() == Some(e1_segments.as_slice()) && e1_is_dir {
            let e1 = self.staged.take().expect("staged entry exists");
            self.base_abs = Some(e1.segments);
            return Ok(self.process_with_base(segments, &raw.props, skipped));
        }
        if e1_parent.as_deref() == Some(segments.as_slice()) && Self::is_directory(&raw.props) {
            let e1 = self.staged.take().expect("staged entry exists");
            self.base_abs = Some(segments);
            return Ok(self.process_with_base(e1.segments, &e1.props, skipped));
        }
        if let (Some(p1), Some(p2)) = (e1_parent, e2_parent) {
            if p1 == p2 {
                let e1 = self.staged.take().expect("staged entry exists");
                self.base_abs = Some(p1);
                let mut out = self.process_with_base(e1.segments, &e1.props, skipped);
                out.extend(self.process_with_base(segments, &raw.props, skipped));
                return Ok(out);
            }
        }

        skipped.fetch_add(1, Ordering::Relaxed);
        self.conflict = true;
        Ok(Vec::new())
    }

    fn finish(&self) -> Result<Vec<DirEntry>, ProtocolError> {
        if self.base_abs.is_some() {
            return Ok(Vec::new());
        }
        if self.conflict {
            return Err(ProtocolError::InvalidResponse(
                "WebDAV entries do not share a parent directory".to_string(),
            ));
        }
        let Some(staged) = self.staged.as_ref() else {
            return Err(ProtocolError::InvalidResponse(
                "WebDAV response did not identify a directory".to_string(),
            ));
        };
        let parent_matches_request =
            parent_segments(&staged.segments).as_deref() == Some(self.request_abs.as_slice());
        if parent_matches_request || !Self::is_directory(&staged.props) {
            let name = staged.segments.last().cloned().unwrap_or_default();
            return Ok(vec![self.child_entry(&name, &staged.props)]);
        }
        // A lone directory that is not a child of the requested path is the
        // requested directory itself: an empty folder.
        Ok(Vec::new())
    }
}

struct StatAssembler {
    request_url: Url,
    request_rel: String,
    entry: Option<DirEntry>,
}

impl StatAssembler {
    fn new(request_url: Url, request_rel: String) -> Result<Self, ProtocolError> {
        decode_url_path(&request_url)?;
        Ok(Self {
            request_url,
            request_rel,
            entry: None,
        })
    }

    fn accept(
        &mut self,
        raw: RawResponse,
        skipped: &Arc<AtomicU64>,
    ) -> Result<Vec<DirEntry>, ProtocolError> {
        if raw
            .response_status
            .is_some_and(|status| !(200..300).contains(&status))
            || !raw.has_200_propstat
        {
            skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(Vec::new());
        }
        if decode_href(&self.request_url, &raw.href).is_err() {
            skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(Vec::new());
        }
        if self.entry.is_some() {
            return Ok(Vec::new());
        }
        let name = self
            .request_rel
            .rsplit('/')
            .next()
            .unwrap_or(self.request_rel.as_str())
            .to_string();
        let entry = DirEntry {
            name,
            path: self.request_rel.clone(),
            kind: raw.props.kind.unwrap_or(EntryKind::Other),
            size: if raw.props.kind == Some(EntryKind::Directory) {
                None
            } else {
                raw.props.size
            },
            modified: raw.props.modified,
            etag: raw.props.etag.clone(),
            hidden: None,
            symlink: false,
        };
        self.entry = Some(entry.clone());
        Ok(vec![entry])
    }

    fn finish(&self) -> Result<Vec<DirEntry>, ProtocolError> {
        if self.entry.is_none() {
            return Err(ProtocolError::InvalidResponse(
                "WebDAV response did not identify the requested entry".to_string(),
            ));
        }
        Ok(Vec::new())
    }
}

fn decode_href(request_url: &Url, href: &str) -> Result<Vec<String>, ()> {
    let joined = request_url.join(href).map_err(|_| ())?;
    decode_segments(joined.path())
}

fn parent_segments(segments: &[String]) -> Option<Vec<String>> {
    if segments.is_empty() {
        return None;
    }
    Some(segments[..segments.len() - 1].to_vec())
}

fn decode_segments(path: &str) -> Result<Vec<String>, ()> {
    let trimmed = path.trim_matches('/');
    let mut out = Vec::new();
    if trimmed.is_empty() {
        return Ok(out);
    }
    for raw in trimmed.split('/') {
        if raw.is_empty() {
            continue;
        }
        let decoded = percent_decode_str(raw).decode_utf8().map_err(|_| ())?;
        if decoded.is_empty()
            || decoded.contains('/')
            || decoded.contains('\\')
            || decoded.contains('\0')
            || decoded == "."
            || decoded == ".."
        {
            return Err(());
        }
        out.push(decoded.into_owned());
    }
    Ok(out)
}

fn decode_url_path(url: &Url) -> Result<Vec<String>, ProtocolError> {
    decode_segments(url.path()).map_err(|_| {
        ProtocolError::InvalidResponse("WebDAV request path is not valid UTF-8".to_string())
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    None,
    Status,
    Length,
    LastModified,
    Etag,
}

#[derive(Default, Clone, Debug)]
struct Props {
    kind: Option<EntryKind>,
    size: Option<u64>,
    modified: Option<SystemTime>,
    etag: Option<String>,
}

impl Props {
    fn merge(&mut self, other: Props) {
        if other.kind.is_some() {
            self.kind = other.kind;
        }
        if other.size.is_some() {
            self.size = other.size;
        }
        if other.modified.is_some() {
            self.modified = other.modified;
        }
        if other.etag.is_some() {
            self.etag = other.etag;
        }
    }
}

#[derive(Default)]
struct PropstatBuilder {
    status: Option<u16>,
    props: Props,
}

fn local_name(bytes: &[u8]) -> String {
    let full = String::from_utf8_lossy(bytes);
    full.rsplit(':').next().unwrap_or(full.as_ref()).to_string()
}

fn parse_status_code(text: &str) -> Option<u16> {
    let mut parts = text.split_whitespace();
    let _version = parts.next()?;
    parts.next()?.parse::<u16>().ok()
}

fn unescape_predefined(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            out.push(ch);
            continue;
        }
        let mut entity = String::new();
        let mut copied = String::from("&");
        let mut terminated = false;
        while let Some(&next) = chars.peek() {
            if next == ';' {
                chars.next();
                terminated = true;
                break;
            }
            if next == '&' || next == '<' || next.is_whitespace() {
                break;
            }
            entity.push(next);
            copied.push(next);
            chars.next();
        }
        if !terminated {
            out.push_str(&copied);
            continue;
        }
        match entity.as_str() {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                if let Ok(value) = u32::from_str_radix(&entity[2..], 16) {
                    if let Some(decoded) = char::from_u32(value) {
                        out.push(decoded);
                        continue;
                    }
                }
                out.push_str(&copied);
                out.push(';');
            }
            _ if entity.starts_with('#') => {
                if let Ok(value) = entity[1..].parse::<u32>() {
                    if let Some(decoded) = char::from_u32(value) {
                        out.push(decoded);
                        continue;
                    }
                }
                out.push_str(&copied);
                out.push(';');
            }
            _ => {
                // Custom XML entities are intentionally not expanded.
                out.push_str(&copied);
                out.push(';');
            }
        }
    }
    out
}

fn parse_http_date(input: &str) -> Option<SystemTime> {
    let input = input.trim();
    let (day, month, year, time) = if let Some((_, rest)) = input.split_once(',') {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() < 4 {
            return None;
        }
        let day: u32 = parts[0].parse().ok()?;
        let month = month_number(parts[1])?;
        let year: i64 = parts[2].parse().ok()?;
        let time = parts[3];
        (day, month, year, time)
    } else {
        let parts: Vec<&str> = input.split_whitespace().collect();
        // asctime: "Sun Nov  6 08:49:37 1994"
        if parts.len() < 5 {
            return None;
        }
        let month = month_number(parts[1])?;
        let day: u32 = parts[2].parse().ok()?;
        let time = parts[3];
        let year: i64 = parts[4].parse().ok()?;
        (day, month, year, time)
    };
    if !(1..=31).contains(&day) || !(0..=9999).contains(&year) {
        return None;
    }
    let mut clock = time.split(':');
    let hour: i64 = clock.next()?.parse().ok()?;
    let minute: i64 = clock.next()?.parse().ok()?;
    let second: i64 = clock.next()?.parse().ok()?;
    if clock.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(hour.checked_mul(3_600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second)?;
    if seconds < 0 {
        return None;
    }
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds as u64))
}

fn month_number(name: &str) -> Option<u32> {
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    months
        .iter()
        .position(|month| month.eq_ignore_ascii_case(name))
        .map(|index| index as u32 + 1)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = month as i64 + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn raw(href: &str, kind: EntryKind) -> RawResponse {
        RawResponse {
            href: href.to_string(),
            props: Props {
                kind: Some(kind),
                ..Props::default()
            },
            response_status: None,
            has_200_propstat: true,
        }
    }

    fn dir_href(prefix: &str, name: &str) -> String {
        format!("{prefix}/{name}")
    }

    fn file_href(prefix: &str, name: &str) -> String {
        format!("{prefix}/{name}")
    }

    fn run_assembler(
        entries: &[RawResponse],
        request_url: &str,
    ) -> Result<(Vec<String>, u64), ProtocolError> {
        let mut assembler =
            DirectoryAssembler::new(Url::parse(request_url).unwrap(), String::new())?;
        let skipped = Arc::new(AtomicU64::new(0));
        let mut names = Vec::new();
        for entry in entries {
            names.extend(
                assembler
                    .accept(entry.clone(), &skipped)?
                    .into_iter()
                    .map(|entry| entry.name),
            );
        }
        names.extend(assembler.finish()?.into_iter().map(|entry| entry.name));
        Ok((names, skipped.load(Ordering::Relaxed)))
    }

    fn heap_permute<T: Clone>(items: &mut Vec<T>, k: usize, f: &mut impl FnMut(&[T])) {
        if k <= 1 {
            f(items);
            return;
        }
        for i in 0..k {
            heap_permute(items, k - 1, f);
            if k.is_multiple_of(2) {
                items.swap(i, k - 1);
            } else {
                items.swap(0, k - 1);
            }
        }
    }

    #[test]
    fn assembler_handles_every_order_with_or_without_self_and_prefixes() {
        let expected = ["D1", "D2", "D3", "F1", "F2", "F3"];
        for prefix in ["/dav", "/prefix/dav"] {
            for with_self in [false, true] {
                let mut entries = vec![
                    raw(&dir_href(prefix, "D1"), EntryKind::Directory),
                    raw(&dir_href(prefix, "D2"), EntryKind::Directory),
                    raw(&dir_href(prefix, "D3"), EntryKind::Directory),
                    raw(&file_href(prefix, "F1"), EntryKind::File),
                    raw(&file_href(prefix, "F2"), EntryKind::File),
                    raw(&file_href(prefix, "F3"), EntryKind::File),
                ];
                if with_self {
                    entries.push(raw(&format!("{prefix}/"), EntryKind::Directory));
                }
                let count = entries.len();
                let mut permutations = 0usize;
                heap_permute(&mut entries, count, &mut |perm| {
                    let (mut names, skipped) =
                        run_assembler(perm, "http://example.test/dav/").unwrap();
                    names.sort();
                    assert_eq!(
                        names, expected,
                        "prefix={prefix} self={with_self} order={perm:?}"
                    );
                    assert_eq!(skipped, 0);
                    permutations += 1;
                });
                assert!(permutations > 0);
            }
        }
    }

    #[test]
    fn assembler_subfolders_empty_folder_and_prefixed_layer() {
        for prefix in ["/dav", "/prefix/dav"] {
            let only_dirs: Vec<_> = ["D1", "D2", "D3"]
                .iter()
                .map(|name| raw(&dir_href(prefix, name), EntryKind::Directory))
                .collect();
            let (names, skipped) = run_assembler(&only_dirs, "http://example.test/dav/").unwrap();
            assert_eq!(names, vec!["D1", "D2", "D3"]);
            assert_eq!(skipped, 0);
        }

        let single = vec![raw("/dav/OnlyDir", EntryKind::Directory)];
        let (names, skipped) = run_assembler(&single, "http://example.test/dav/").unwrap();
        assert_eq!(names, vec!["OnlyDir"]);
        assert_eq!(skipped, 0);

        for self_href in ["/dav/", "/prefix/dav/"] {
            let empty = vec![raw(self_href, EntryKind::Directory)];
            let (names, skipped) = run_assembler(&empty, "http://example.test/dav/").unwrap();
            assert!(names.is_empty(), "self href {self_href}");
            assert_eq!(skipped, 0);
        }

        let prefixed = vec![
            raw("/dav/files/", EntryKind::Directory),
            raw("/dav/files/a.txt", EntryKind::File),
        ];
        let (names, skipped) = run_assembler(&prefixed, "http://example.test/dav/").unwrap();
        assert_eq!(names, vec!["a.txt"]);
        assert_eq!(skipped, 0);

        let consecutive = vec![
            raw("/dav/", EntryKind::Directory),
            raw("/dav//Movies/", EntryKind::Directory),
        ];
        let (names, skipped) = run_assembler(&consecutive, "http://example.test/dav/").unwrap();
        assert_eq!(names, vec!["Movies"]);
        assert_eq!(skipped, 0);
        assert_eq!(
            decode_segments("/dav//Movies/").unwrap(),
            vec!["dav", "Movies"]
        );

        let conflict = vec![
            raw("/x/one.txt", EntryKind::File),
            raw("/y/two.txt", EntryKind::File),
        ];
        assert!(matches!(
            run_assembler(&conflict, "http://example.test/dav/"),
            Err(ProtocolError::InvalidResponse(_))
        ));
    }
}

#[cfg(test)]
mod xml_entity_tests {
    use super::*;

    fn parse(xml: &str) -> RawResponse {
        parse_response(xml.as_bytes()).expect("response should parse")
    }

    #[test]
    fn href_entities_and_numeric_references_are_decoded() {
        let xml = r##"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/Alpha &amp; Beta &#20013;/&#x4E2D;&lt;.mkv&amp;&amp;</d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"##;
        assert_eq!(parse(xml).href, "/dav/Alpha & Beta 中/中<.mkv&&");
    }

    #[test]
    fn href_cdata_is_taken_literally() {
        let xml = r##"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href><![CDATA[/dav/Raw &amp; <x>/]]></d:href><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"##;
        assert_eq!(parse(xml).href, "/dav/Raw &amp; <x>/");
    }

    #[test]
    fn displayname_and_etag_entities_do_not_break_the_entry() {
        let xml = r##"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/folder/</d:href><d:propstat><d:prop><d:displayname>Alpha &amp; Beta &#20013;</d:displayname><d:resourcetype><d:collection/></d:resourcetype><d:getetag>&quot;e&#x4E2D;&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"##;
        let response = parse(xml);
        assert_eq!(response.href, "/dav/folder/");
        assert!(response.has_200_propstat);
        assert_eq!(response.props.kind, Some(EntryKind::Directory));
        assert_eq!(response.props.etag.as_deref(), Some("\"e中\""));
    }

    #[test]
    fn etag_cdata_is_taken_literally() {
        let xml = r##"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/file.mkv</d:href><d:propstat><d:prop><d:resourcetype/><d:getetag><![CDATA["c&d"]]></d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"##;
        assert_eq!(parse(xml).props.etag.as_deref(), Some("\"c&d\""));
    }

    #[test]
    fn line_breaks_around_values_are_ignored() {
        let xml = "<?xml version=\"1.0\"?>\r\n<d:multistatus xmlns:d=\"DAV:\">\r\n <d:response>\r\n  \
                   <d:href>\r\n   /dav/A &amp; &#20013;.mkv\r\n  </d:href>\r\n  <d:propstat>\r\n   \
                   <d:prop>\r\n    <d:resourcetype/>\r\n    <d:getcontentlength>\n 42\n </d:getcontentlength>\n    \
                   <d:getetag>\n <![CDATA[\"e\"]]>\n </d:getetag>\n   </d:prop>\r\n   \
                   <d:status>\r\n    HTTP/1.1 200 OK\r\n   </d:status>\r\n  </d:propstat>\r\n </d:response>\r\n\
                   </d:multistatus>";
        let response = parse(xml);
        assert_eq!(response.href, "/dav/A & 中.mkv");
        assert!(response.has_200_propstat);
        assert_eq!(response.props.size, Some(42));
        assert_eq!(response.props.etag.as_deref(), Some("\"e\""));
    }
}
