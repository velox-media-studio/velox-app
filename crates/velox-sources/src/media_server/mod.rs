//! A Jellyfin or Emby server as a read-only [`FileSystem`].
//!
//! Errors, `Debug` output and logs here never carry the token, the password or
//! the user name.

mod paths;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use velox_mediaserver::{
    ClientOptions, CollectionKind, ImageType, ItemQuery, Library, MediaItem, MediaKind,
    MediaServer, MediaServerError, RequestSpec, ServerKind, Session,
};
use velox_model::library::SourceKind;
use velox_protocol::source::BoxFuture;
use velox_protocol::{
    path_segments, Auth, CertificateInfo, DirEntries, DirEntry, EntryKind, FileSystem, HttpClient,
    HttpConfig, HttpMediaSource, LinkState, MediaSource, ProtocolError,
};

use crate::error::SourceError;
use crate::secret::{Secret, SecretService};

use paths::{
    decode_id, display_name, encode_id, entry, item_entries, parse_leaf, subtitle_files, Leaf,
};
pub use paths::{
    image_path, is_disc_path, library_folder, library_id, library_versions, video_ids, video_path,
    LibraryVersion, ServerImage,
};

const PAGE_SIZE: u32 = 200;
const MAX_KNOWN_ENTRIES: usize = 20_000;
const MAX_SUBTITLE_BYTES: u64 = 32 * 1024 * 1024;
/// How long a refused sign-in answers for the requests that queued behind it.
const REFUSAL_HOLD: Duration = Duration::from_secs(2);
const POSTER_WIDTH: u32 = 1000;
const BACKDROP_WIDTH: u32 = 1920;

/// Why a server operation failed, where [`SourceError`] alone is too coarse.
#[derive(Clone, PartialEq, Eq)]
pub enum ServerProblem {
    /// The server answers at another address, or only over plain HTTP. No
    /// password has been sent there.
    AddressChanged {
        address: String,
    },
    TooOld {
        version: String,
        minimum: String,
    },
    AccountDisabled,
    TimedOut,
    /// The address now belongs to another server, whose ids mean other things.
    /// No password has been sent to it.
    DifferentServer,
}

impl fmt::Debug for ServerProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AddressChanged { .. } => "AddressChanged",
            Self::TooOld { .. } => "TooOld",
            Self::AccountDisabled => "AccountDisabled",
            Self::TimedOut => "TimedOut",
            Self::DifferentServer => "DifferentServer",
        })
    }
}

/// Where a saved source keeps its login session.
#[derive(Clone)]
pub struct SessionStore {
    pub secrets: SecretService,
    pub reference: String,
}

/// Kept in place of a login session once the server turns the password down, so
/// that the next run does not sign in with it again. A server locks an account
/// after a few wrong passwords.
const REJECTED: &str = r#"{"rejected":true}"#;

impl SessionStore {
    async fn is_rejected(&self) -> Result<bool, SourceError> {
        let kept = self.secrets.load(&self.reference).await?;
        Ok(kept.is_some_and(|secret| secret.expose() == REJECTED))
    }

    /// Lets the password be tried again. A login session is left alone.
    pub(crate) async fn forget_rejection(&self) {
        if matches!(self.is_rejected().await, Ok(true))
            && self.secrets.delete(&self.reference).await.is_err()
        {
            tracing::warn!("the refused sign-in could not be forgotten");
        }
    }
}

/// Everything needed to talk to one server. Building from it does no I/O.
pub struct ServerSpec {
    pub kind: SourceKind,
    /// Normalized base URL, as stored for the source.
    pub address: String,
    pub username: String,
    pub password: Secret,
    pub trusted_cert_fingerprints: Vec<String>,
    pub device_name: String,
    /// Random string made once for this installation.
    pub install_id: String,
    pub sessions: Option<SessionStore>,
    /// The server this source was added from, once it is known.
    pub server_id: Option<String>,
    pub request_timeout: Duration,
}

/// Source options that tell one account of one server from another.
pub(crate) const SERVER_ID_OPTION: &str = "server_id";
pub(crate) const USER_ID_OPTION: &str = "server_user_id";

/// A library as offered when choosing what to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerLibrary {
    pub path: String,
    pub name: String,
    pub collection: CollectionKind,
    /// Movies and series inside, for libraries that hold them.
    pub movies: Option<u64>,
    pub shows: Option<u64>,
}

impl ServerLibrary {
    /// Libraries holding nothing this app plays.
    pub fn is_locked(&self) -> bool {
        is_locked(self.collection)
    }
}

fn is_locked(collection: CollectionKind) -> bool {
    matches!(
        collection,
        CollectionKind::Music
            | CollectionKind::Photos
            | CollectionKind::Books
            | CollectionKind::LiveTv
            | CollectionKind::Playlists
    )
}

/// The id sent to the server for this installation and account. Sources get
/// their own, because a new sign-in ends the session the same device had.
fn device_id(install_id: &str, address: &str, username: &str) -> String {
    let mut hash = Sha256::new();
    for part in [install_id, address, &username.to_lowercase()] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    hash.finalize()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Clone)]
struct Connected {
    server: Arc<dyn MediaServer>,
    http: Arc<HttpClient>,
    generation: u64,
}

#[derive(Default)]
struct Slot {
    connected: Option<Connected>,
    generation: u64,
    refused: Option<(Instant, ProtocolFailure)>,
}

/// A failure that can be handed to several waiting requests.
#[derive(Clone)]
enum ProtocolFailure {
    Server(MediaServerError),
    Certificate(CertificateInfo),
    Keychain(SourceError),
    OtherServer,
}

struct Inner {
    spec: ServerSpec,
    slot: tokio::sync::Mutex<Slot>,
    generations: AtomicU64,
    retired: AtomicBool,
    problem: Mutex<Option<ServerProblem>>,
    libraries: Mutex<Option<Vec<Library>>>,
    /// What listings showed, by path, so that `stat` need not ask again.
    entries: Mutex<HashMap<String, DirEntry>>,
    kinds: Mutex<HashMap<String, MediaKind>>,
}

/// One server as a filesystem of its video libraries.
#[derive(Clone)]
pub struct MediaServerFileSystem {
    inner: Arc<Inner>,
}

impl fmt::Debug for MediaServerFileSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaServerFileSystem")
            .field("kind", &self.inner.spec.kind)
            .finish()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A certificate refusal carries no certificate, so ask again for its details.
async fn presented_certificate(address: &str) -> Option<CertificateInfo> {
    let base = if address.contains("://") {
        address.to_string()
    } else {
        format!("https://{address}")
    };
    let mut url = url::Url::parse(&base).ok()?;
    let explicit_port = url.port().is_some();
    let path = format!("{}/System/Info/Public", url.path().trim_end_matches('/'));
    url.set_path(&path);
    let mut ports = vec![url.port()];
    if !explicit_port {
        ports.extend([Some(8920), Some(8096)]);
    }
    for port in ports {
        url.set_port(port).ok()?;
        let config = HttpConfig::default().with_timeout(Duration::from_secs(5));
        let client = HttpClient::new_for_url(config, url.as_str()).ok()?;
        if let Err(ProtocolError::CertificateUntrusted(info)) =
            client.probe("GET", url.as_str(), &[], None).await
        {
            return Some(info);
        }
    }
    None
}

impl Inner {
    fn options(&self, device_id: String) -> ClientOptions {
        ClientOptions {
            device_name: self.spec.device_name.clone(),
            device_id,
            pinned_cert_sha256: self.spec.trusted_cert_fingerprints.last().cloned(),
            request_timeout: self.spec.request_timeout,
            ..ClientOptions::default()
        }
    }

    fn own_device_id(&self) -> String {
        device_id(
            &self.spec.install_id,
            &self.spec.address,
            &self.spec.username,
        )
    }

    async fn failure(&self, error: MediaServerError) -> ProtocolFailure {
        if error == MediaServerError::UntrustedCertificate {
            if let Some(info) = presented_certificate(&self.spec.address).await {
                return ProtocolFailure::Certificate(info);
            }
        }
        ProtocolFailure::Server(error)
    }

    async fn stored_session(&self) -> Result<Option<Session>, ProtocolFailure> {
        let Some(store) = &self.spec.sessions else {
            return Ok(None);
        };
        let secret = store
            .secrets
            .load(&store.reference)
            .await
            .map_err(ProtocolFailure::Keychain)?;
        Ok(secret
            .and_then(|secret| serde_json::from_str::<Session>(secret.expose()).ok())
            .filter(|session| {
                session.base_url == self.spec.address
                    && session.username.to_lowercase() == self.spec.username.to_lowercase()
            }))
    }

    async fn keep_rejection(&self) {
        let Some(store) = &self.spec.sessions else {
            return;
        };
        if self.retired.load(Ordering::SeqCst) {
            return;
        }
        let saved = store
            .secrets
            .save(&store.reference, &Secret::new(REJECTED.to_string()))
            .await;
        if saved.is_err() {
            tracing::warn!("the refused sign-in was not kept");
        }
        // Removed while it was being written.
        if self.retired.load(Ordering::SeqCst) {
            let _ = store.secrets.delete(&store.reference).await;
        }
    }

    /// Keeps the session for next time. Failing only costs a sign-in later.
    async fn keep_session(&self, server: &Arc<dyn MediaServer>) {
        let (Some(store), Some(session)) = (&self.spec.sessions, server.session()) else {
            return;
        };
        if self.retired.load(Ordering::SeqCst) {
            return;
        }
        let Ok(json) = serde_json::to_string(&session) else {
            return;
        };
        let saved = store
            .secrets
            .save(&store.reference, &Secret::new(json))
            .await;
        if saved.is_err() {
            tracing::warn!("login session was not kept");
        }
        // Removed while it was being written.
        if self.retired.load(Ordering::SeqCst) {
            let _ = store.secrets.delete(&store.reference).await;
        }
    }

    async fn sign_in(&self, address: &str) -> Result<Arc<dyn MediaServer>, ProtocolFailure> {
        let options = self.options(self.own_device_id());
        // Ask who is there before the password goes to it.
        if let Some(expected) = &self.spec.server_id {
            match velox_mediaserver::probe(address, &options).await {
                Ok(info) if &info.server_id != expected => {
                    return Err(ProtocolFailure::OtherServer)
                }
                Ok(_) => {}
                Err(error) => return Err(self.failure(error).await),
            }
        }
        match velox_mediaserver::login(
            address,
            &self.spec.username,
            self.spec.password.expose(),
            &options,
        )
        .await
        {
            Ok(server) => Ok(server),
            Err(error) => Err(self.failure(error).await),
        }
    }

    fn connected(&self, server: Arc<dyn MediaServer>) -> Result<Connected, ProtocolFailure> {
        // Every request of a session carries the same headers.
        let sample = server
            .stream_request("item", "source")
            .map_err(ProtocolFailure::Server)?;
        let mut config = HttpConfig::default().with_auth(Auth::Headers(sample.headers));
        if let Some(pin) = self.spec.trusted_cert_fingerprints.last() {
            config = config.with_pinned_cert_sha256(pin.clone());
        }
        let http = HttpClient::new_for_url(config, &server.server_info().base_url)
            .map_err(|_| ProtocolFailure::Server(MediaServerError::InvalidAddress))?;
        Ok(Connected {
            server,
            http,
            generation: self.generations.fetch_add(1, Ordering::SeqCst) + 1,
        })
    }

    /// The signed-in client. `stale` is the generation the server refused.
    async fn client(&self, stale: Option<u64>) -> Result<Connected, ProtocolFailure> {
        let mut slot = self.slot.lock().await;
        if let Some(connected) = &slot.connected {
            if stale.is_none_or(|stale| connected.generation != stale) {
                return Ok(connected.clone());
            }
            slot.connected = None;
        }
        if let Some((at, failure)) = &slot.refused {
            if at.elapsed() < REFUSAL_HOLD {
                return Err(failure.clone());
            }
        }
        if let Some(store) = &self.spec.sessions {
            let rejected = store.is_rejected().await;
            if rejected.map_err(ProtocolFailure::Keychain)? {
                return Err(ProtocolFailure::Server(
                    MediaServerError::InvalidCredentials,
                ));
            }
        }
        let mut restored = None;
        if stale.is_none() {
            if let Some(session) = self.stored_session().await? {
                let options = self.options(session.device_id.clone());
                match velox_mediaserver::resume(session, &options).await {
                    Ok(server) => restored = Some(server),
                    Err(MediaServerError::NotAuthenticated) => {}
                    Err(error) => return Err(self.failure(error).await),
                }
            }
        }
        let server = match restored {
            Some(server) => server,
            None => match self.sign_in(&self.spec.address).await {
                Ok(server) => {
                    self.keep_session(&server).await;
                    server
                }
                Err(failure) => {
                    if matches!(
                        failure,
                        ProtocolFailure::Server(MediaServerError::InvalidCredentials)
                    ) {
                        self.keep_rejection().await;
                    }
                    slot.refused = Some((Instant::now(), failure.clone()));
                    return Err(failure);
                }
            },
        };
        let connected = self.connected(server)?;
        slot.refused = None;
        *lock(&self.problem) = None;
        slot.generation = connected.generation;
        slot.connected = Some(connected.clone());
        Ok(connected)
    }

    /// Records what the app may want to say, and turns the failure into the
    /// error the rest of the source layer understands.
    fn protocol(&self, failure: ProtocolFailure) -> ProtocolError {
        let error = match failure {
            ProtocolFailure::Certificate(info) => return ProtocolError::CertificateUntrusted(info),
            ProtocolFailure::Keychain(SourceError::KeychainLocked) => {
                return ProtocolError::KeychainLocked
            }
            ProtocolFailure::Keychain(_) => return ProtocolError::KeychainUnavailable,
            ProtocolFailure::OtherServer => {
                *lock(&self.problem) = Some(ServerProblem::DifferentServer);
                return ProtocolError::Unsupported("a different server answers here".into());
            }
            ProtocolFailure::Server(error) => error,
        };
        if let Some(problem) = problem_of(&error) {
            *lock(&self.problem) = Some(problem);
        }
        match error {
            MediaServerError::Connection => {
                ProtocolError::Unreachable("could not reach the server".into())
            }
            MediaServerError::Timeout => ProtocolError::Timeout(Duration::from_secs(30)),
            MediaServerError::CertificateChanged { presented, .. } => {
                ProtocolError::CertificateUntrusted(presented)
            }
            MediaServerError::UntrustedCertificate => {
                ProtocolError::Unreachable("the certificate is not trusted".into())
            }
            MediaServerError::NotAuthenticated | MediaServerError::InvalidCredentials => {
                ProtocolError::Unauthorized
            }
            MediaServerError::Forbidden => {
                ProtocolError::PermissionDenied("permission denied".into())
            }
            MediaServerError::NotFound | MediaServerError::InvalidIdentifier => {
                ProtocolError::NotFound("not found".into())
            }
            MediaServerError::Server { status } if status >= 500 || status == 429 => {
                ProtocolError::Transient("the server is busy".into())
            }
            MediaServerError::UnsupportedServerVersion { .. } | MediaServerError::Unsupported => {
                ProtocolError::Unsupported("this server is not supported".into())
            }
            _ => ProtocolError::InvalidResponse("unexpected server answer".into()),
        }
    }

    /// A sign-in that fails during an operation. Anything the server says no
    /// with means the stored password no longer gets in.
    fn refusal(&self, failure: ProtocolFailure) -> ProtocolError {
        if let ProtocolFailure::Server(MediaServerError::Forbidden) = &failure {
            *lock(&self.problem) = Some(ServerProblem::AccountDisabled);
            return ProtocolError::Unauthorized;
        }
        self.protocol(failure)
    }

    /// Runs one API request, signing in again once if the token is refused.
    async fn call<T, F, Fut>(&self, request: F) -> Result<T, ProtocolError>
    where
        F: Fn(Arc<dyn MediaServer>) -> Fut,
        Fut: std::future::Future<Output = Result<T, MediaServerError>>,
    {
        let connected = self.client(None).await.map_err(|f| self.refusal(f))?;
        match request(Arc::clone(&connected.server)).await {
            Err(MediaServerError::NotAuthenticated) => {
                let connected = self
                    .client(Some(connected.generation))
                    .await
                    .map_err(|f| self.refusal(f))?;
                match request(connected.server).await {
                    Ok(value) => Ok(value),
                    Err(error) => Err(self.protocol(ProtocolFailure::Server(error))),
                }
            }
            Ok(value) => Ok(value),
            Err(error) => Err(self.protocol(self.failure(error).await)),
        }
    }

    /// Fetches a whole resource, with the same single sign-in on refusal.
    async fn fetch(
        &self,
        spec: impl Fn(&dyn MediaServer) -> Result<RequestSpec, MediaServerError>,
        max_bytes: u64,
    ) -> Result<Bytes, ProtocolError> {
        let mut stale = None;
        loop {
            let connected = self.client(stale).await.map_err(|f| self.refusal(f))?;
            let request = spec(connected.server.as_ref())
                .map_err(|error| self.protocol(ProtocolFailure::Server(error)))?;
            match connected.http.read_small(&request.url, max_bytes).await {
                Err(ProtocolError::Unauthorized) if stale.is_none() => {
                    stale = Some(connected.generation);
                }
                other => return other,
            }
        }
    }

    async fn libraries(&self, fresh: bool) -> Result<Vec<Library>, ProtocolError> {
        if !fresh {
            if let Some(libraries) = lock(&self.libraries).clone() {
                return Ok(libraries);
            }
        }
        let libraries = self
            .call(|server| async move { server.list_libraries().await })
            .await?
            .libraries;
        *lock(&self.libraries) = Some(libraries.clone());
        Ok(libraries)
    }

    async fn item(&self, id: &str) -> Result<MediaItem, ProtocolError> {
        self.call(|server| async move { server.get_item(id).await })
            .await
    }

    fn remember(&self, entries: &[DirEntry]) {
        let mut known = lock(&self.entries);
        if known.len() + entries.len() > MAX_KNOWN_ENTRIES {
            known.clear();
        }
        for entry in entries {
            known.insert(entry.path.clone(), entry.clone());
        }
    }

    /// The entries of one item in `folder`, noting what each folder is.
    fn entries_of(&self, folder: &str, items: &[MediaItem]) -> Vec<DirEntry> {
        let mut out = Vec::new();
        for item in items {
            let entries = item_entries(folder, item);
            if entries
                .first()
                .is_some_and(|entry| entry.kind == EntryKind::Directory)
            {
                lock(&self.kinds).insert(item.id.clone(), item.kind);
            }
            out.extend(entries);
        }
        self.remember(&out);
        out
    }
}

fn problem_of(error: &MediaServerError) -> Option<ServerProblem> {
    match error {
        MediaServerError::AddressChanged { base_url } => Some(ServerProblem::AddressChanged {
            address: base_url.clone(),
        }),
        MediaServerError::UnsupportedServerVersion { current, minimum } => {
            Some(ServerProblem::TooOld {
                version: current.clone(),
                minimum: minimum.clone(),
            })
        }
        MediaServerError::Timeout => Some(ServerProblem::TimedOut),
        _ => None,
    }
}

/// How one folder's children are asked for.
enum Children {
    Movies(String),
    Series(String),
    MoviesAndSeries(String),
    Seasons(String),
    Episodes(String, String),
    Folder(String),
}

impl Inner {
    async fn children_of(&self, segments: &[&str]) -> Result<Children, ProtocolError> {
        let ids: Vec<String> = segments.iter().map(|segment| decode_id(segment)).collect();
        let library = self
            .libraries(false)
            .await?
            .into_iter()
            .find(|library| library.id == ids[0])
            .filter(|library| !is_locked(library.collection_type))
            .ok_or_else(|| ProtocolError::NotFound("no such library".into()))?;
        let depth = ids.len();
        let last = ids[depth - 1].clone();
        Ok(match (library.collection_type, depth) {
            (CollectionKind::Movies, 1) => Children::Movies(last),
            (CollectionKind::TvShows, 1) => Children::Series(last),
            (CollectionKind::Unknown, 1) => Children::MoviesAndSeries(last),
            (CollectionKind::TvShows | CollectionKind::Unknown, 2) => Children::Seasons(last),
            (CollectionKind::TvShows | CollectionKind::Unknown, 3) => {
                Children::Episodes(ids[1].clone(), last)
            }
            (_, 1) => Children::Folder(last),
            _ => {
                let known = lock(&self.kinds).get(&last).copied();
                let kind = match known {
                    Some(kind) => kind,
                    None => self.item(&last).await?.kind,
                };
                match kind {
                    MediaKind::Series => Children::Seasons(last),
                    MediaKind::Season => Children::Episodes(ids[depth - 2].clone(), last),
                    _ => Children::Folder(last),
                }
            }
        })
    }

    /// One request's worth of children, and where the next one starts.
    async fn page(
        &self,
        folder: &str,
        children: &Children,
        start: u32,
        seen: &mut HashSet<String>,
    ) -> Result<(Vec<DirEntry>, Option<u32>), ProtocolError> {
        let query = |parent: &String, kinds: Vec<MediaKind>, recursive: bool| ItemQuery {
            parent_id: Some(parent.clone()),
            start_index: start,
            limit: Some(PAGE_SIZE),
            kinds,
            recursive,
            ..ItemQuery::default()
        };
        let (page, paged) = match children {
            Children::Movies(id) => {
                let query = query(id, vec![MediaKind::Movie], true);
                let query = &query;
                let page = self
                    .call(|server| async move { server.list_items(query).await })
                    .await?;
                (page, true)
            }
            Children::Series(id) => {
                let query = query(id, vec![MediaKind::Series], true);
                let query = &query;
                let page = self
                    .call(|server| async move { server.list_items(query).await })
                    .await?;
                (page, true)
            }
            Children::MoviesAndSeries(id) => {
                let query = query(id, vec![MediaKind::Movie, MediaKind::Series], true);
                let query = &query;
                let page = self
                    .call(|server| async move { server.list_items(query).await })
                    .await?;
                (page, true)
            }
            Children::Folder(id) => {
                let query = query(id, Vec::new(), false);
                let query = &query;
                let page = self
                    .call(|server| async move { server.list_items(query).await })
                    .await?;
                (page, true)
            }
            Children::Seasons(series) => {
                let mut page = self
                    .call(|server| async move { server.list_seasons(series).await })
                    .await?;
                let all = self
                    .call(|server| async move { server.list_episodes(series, None).await })
                    .await?;
                // Episodes with no season id sit under the series itself.
                page.items.extend(
                    all.items
                        .into_iter()
                        .filter(|item| item.season_id.is_none()),
                );
                (page, false)
            }
            Children::Episodes(series, season) => {
                let page = self
                    .call(|server| async move { server.list_episodes(series, Some(season)).await })
                    .await?;
                (page, false)
            }
        };
        let count = page.items.len() as u32 + page.skipped;
        let next = start + count;
        let total = page.total;
        let items: Vec<MediaItem> = page
            .items
            .into_iter()
            .filter(|item| seen.insert(item.id.clone()))
            .collect();
        // A server that answers the same page again adds nothing and ends it.
        let more = paged
            && count > 0
            && !items.is_empty()
            && total.map_or(count >= PAGE_SIZE, |total| next < total);
        Ok((self.entries_of(folder, &items), more.then_some(next)))
    }
}

impl MediaServerFileSystem {
    /// Does no I/O; the first operation signs in.
    pub fn new(spec: ServerSpec) -> Self {
        Self {
            inner: Arc::new(Inner {
                spec,
                slot: tokio::sync::Mutex::new(Slot::default()),
                generations: AtomicU64::new(0),
                retired: AtomicBool::new(false),
                problem: Mutex::new(None),
                libraries: Mutex::new(None),
                entries: Mutex::new(HashMap::new()),
                kinds: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Signs in at an address the user typed, for a source not yet saved.
    pub(crate) async fn connect(
        spec: ServerSpec,
        typed_address: &str,
    ) -> Result<(Self, velox_mediaserver::ServerInfo), SourceError> {
        let mut spec = spec;
        let trusted = spec.trusted_cert_fingerprints.clone();
        let probe_fs = Self::new(ServerSpec {
            request_timeout: ClientOptions::default().request_timeout,
            address: typed_address.to_string(),
            password: spec.password.clone(),
            username: spec.username.clone(),
            trusted_cert_fingerprints: trusted.clone(),
            device_name: spec.device_name.clone(),
            install_id: spec.install_id.clone(),
            kind: spec.kind,
            sessions: None,
            server_id: spec.server_id.clone(),
        });
        let server = match probe_fs.inner.sign_in(typed_address).await {
            Ok(server) => server,
            Err(failure) => return Err(connect_error(failure, &trusted)),
        };
        let info = server.server_info().clone();
        spec.address = info.base_url.clone();
        spec.server_id = Some(info.server_id.clone());
        spec.kind = match info.kind {
            ServerKind::Emby => SourceKind::Emby,
            _ => SourceKind::Jellyfin,
        };
        let fs = Self::new(spec);
        let connected = fs
            .inner
            .connected(server)
            .map_err(|failure| connect_error(failure, &trusted))?;
        fs.inner.slot.lock().await.connected = Some(connected);
        Ok((fs, info))
    }

    /// Runs one API request, for library and progress work. A refused token is
    /// replaced and the request run once more.
    pub async fn request<T, F, Fut>(&self, request: F) -> Result<T, ProtocolError>
    where
        F: Fn(Arc<dyn MediaServer>) -> Fut,
        Fut: std::future::Future<Output = Result<T, MediaServerError>>,
    {
        self.inner.call(request).await
    }

    /// Server and user id of the signed-in account.
    pub(crate) async fn identity(&self) -> Option<(String, String)> {
        let slot = self.inner.slot.lock().await;
        let session = slot.connected.as_ref()?.server.session()?;
        Some((session.server_id, session.user_id))
    }

    /// Why the last failing operation failed, if there is more to say.
    pub fn problem(&self) -> Option<ServerProblem> {
        lock(&self.inner.problem).clone()
    }

    /// Writes the current session to `sessions`, for a draft being saved.
    pub(crate) async fn save_session(&self, sessions: &SessionStore) {
        let session = self
            .inner
            .slot
            .lock()
            .await
            .connected
            .as_ref()
            .and_then(|connected| connected.server.session());
        let Some(json) = session.and_then(|session| serde_json::to_string(&session).ok()) else {
            return;
        };
        let saved = sessions
            .secrets
            .save(&sessions.reference, &Secret::new(json))
            .await;
        if saved.is_err() {
            tracing::warn!("login session was not kept");
        }
    }

    /// The source is being removed: nothing more is written to the store.
    pub(crate) fn retire(&self) {
        self.inner.retired.store(true, Ordering::SeqCst);
    }

    /// Asks the server to end the stored session. Best effort.
    pub(crate) async fn end_session(&self, session_json: &Secret) {
        let Ok(session) = serde_json::from_str::<Session>(session_json.expose()) else {
            return;
        };
        let options = self.inner.options(session.device_id.clone());
        if let Ok(server) = velox_mediaserver::resume(session, &options).await {
            let _ = server.logout().await;
        }
    }

    /// The libraries, with counts for movie and show libraries.
    pub async fn libraries(&self) -> Result<Vec<ServerLibrary>, ProtocolError> {
        let mut out = Vec::new();
        for library in self.inner.libraries(true).await? {
            let (has_movies, has_shows) = match library.collection_type {
                CollectionKind::Movies => (true, false),
                CollectionKind::TvShows => (false, true),
                // No type set on the server: movies and shows together.
                CollectionKind::Unknown => (true, true),
                _ => (false, false),
            };
            let movies = match has_movies {
                true => self.count(&library.id, MediaKind::Movie).await,
                false => None,
            };
            let shows = match has_shows {
                true => self.count(&library.id, MediaKind::Series).await,
                false => None,
            };
            out.push(ServerLibrary {
                path: encode_id(&library.id),
                name: display_name(&library.name),
                collection: library.collection_type,
                movies,
                shows,
            });
        }
        Ok(out)
    }

    async fn count(&self, library: &str, kind: MediaKind) -> Option<u64> {
        let query = ItemQuery {
            parent_id: Some(library.to_string()),
            limit: Some(1),
            kinds: vec![kind],
            recursive: true,
            ..ItemQuery::default()
        };
        let query = &query;
        let page = self
            .inner
            .call(|server| async move { server.list_items(query).await })
            .await;
        page.ok().and_then(|page| page.total).map(u64::from)
    }

    /// The name a listing or `stat` gave this path.
    pub(crate) fn known_name(&self, path: &str) -> Option<String> {
        lock(&self.inner.entries)
            .get(path)
            .map(|entry| entry.name.clone())
    }

    /// Notes a name read from a listing kept on disk.
    pub(crate) fn note_name(&self, path: &str, name: &str) {
        self.inner.remember(&[entry(
            path.to_string(),
            name.to_string(),
            EntryKind::File,
            None,
            None,
        )]);
    }

    /// A video and the subtitle files the server keeps for it, asking for that
    /// item only.
    pub async fn companions(&self, path: &str) -> Result<Vec<DirEntry>, ProtocolError> {
        let Some(Leaf::Video { item, .. }) = parse_leaf(path) else {
            return Ok(Vec::new());
        };
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let item = self.inner.item(&item).await?;
        let stem = |path: &str| {
            let name = path.rsplit('/').next().unwrap_or(path);
            name.split('.').take(2).collect::<Vec<_>>().join(".")
        };
        let wanted = stem(path);
        Ok(self
            .inner
            .entries_of(folder, std::slice::from_ref(&item))
            .into_iter()
            .filter(|entry| stem(&entry.path) == wanted)
            .collect())
    }

    async fn image(
        &self,
        item: &str,
        image: paths::ServerImage,
        max: u64,
    ) -> Result<Bytes, ProtocolError> {
        let (kind, width) = match image {
            ServerImage::Primary => (ImageType::Primary, POSTER_WIDTH),
            ServerImage::Backdrop => (ImageType::Backdrop, BACKDROP_WIDTH),
        };
        self.inner
            .fetch(
                |server| server.image_request(item, kind, None, Some(width), None),
                max,
            )
            .await
    }

    async fn subtitle(&self, path: &str, item: &str, max: u64) -> Result<Bytes, ProtocolError> {
        let item = self.inner.item(item).await?;
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        for entry in item_entries(folder, &item) {
            let Some(Leaf::Video { version, .. }) = parse_leaf(&entry.path) else {
                continue;
            };
            let Some(found) = item
                .versions
                .iter()
                .find(|one| one.id == version || (one.id.is_empty() && version == item.id))
            else {
                continue;
            };
            let file = subtitle_files(folder, &entry, found)
                .into_iter()
                .find(|file| file.path == path);
            if let Some(file) = file {
                let (id, version) = (item.id.clone(), version.clone());
                return self
                    .inner
                    .fetch(
                        |server| {
                            server.subtitle_request(&id, &version, file.stream_index, file.format)
                        },
                        max,
                    )
                    .await;
            }
        }
        Err(ProtocolError::NotFound("no such subtitle".into()))
    }

    async fn open_stream(
        &self,
        item: &str,
        version: &str,
        stale: Option<u64>,
    ) -> Result<(Arc<HttpMediaSource>, u64), ProtocolError> {
        let mut stale = stale;
        let mut retried = stale.is_some();
        loop {
            let connected = self
                .inner
                .client(stale)
                .await
                .map_err(|f| self.inner.refusal(f))?;
            let request = connected
                .server
                .stream_request(item, version)
                .map_err(|error| self.inner.protocol(ProtocolFailure::Server(error)))?;
            match connected.http.open_media_source(&request.url).await {
                Ok(source) => return Ok((Arc::new(source), connected.generation)),
                Err(ProtocolError::Unauthorized) if !retried => {
                    retried = true;
                    stale = Some(connected.generation);
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn stat_entry(&self, path: &str) -> Result<DirEntry, ProtocolError> {
        let segments = path_segments(path)?;
        let missing = || ProtocolError::NotFound("not found".into());
        let Some(last) = segments.last() else {
            return Ok(entry(
                String::new(),
                String::new(),
                EntryKind::Directory,
                None,
                None,
            ));
        };
        let leaf = parse_leaf(last).ok_or_else(missing)?;
        if let Leaf::Image { item, image } = &leaf {
            let item = self.inner.item(item).await?;
            let tag = match image {
                ServerImage::Primary => item.primary_image_tag,
                ServerImage::Backdrop => item.backdrop_image_tags.into_iter().next(),
            };
            let tag = tag.ok_or_else(missing)?;
            return Ok(entry(
                path.to_string(),
                last.to_string(),
                EntryKind::File,
                None,
                Some(tag),
            ));
        }
        if let Some(known) = lock(&self.inner.entries).get(path) {
            return Ok(known.clone());
        }
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let item = match &leaf {
            Leaf::Folder(id) if segments.len() == 1 => {
                let library = self
                    .inner
                    .libraries(false)
                    .await?
                    .into_iter()
                    .find(|library| &library.id == id)
                    .ok_or_else(missing)?;
                return Ok(entry(
                    path.to_string(),
                    display_name(&library.name),
                    EntryKind::Directory,
                    None,
                    library.primary_image_tag,
                ));
            }
            Leaf::Folder(id) | Leaf::Video { item: id, .. } | Leaf::Subtitle { item: id, .. } => {
                self.inner.item(id).await?
            }
            Leaf::Image { .. } => return Err(missing()),
        };
        self.inner
            .entries_of(folder, std::slice::from_ref(&item))
            .into_iter()
            .find(|entry| entry.path == path)
            .ok_or_else(missing)
    }
}

impl FileSystem for MediaServerFileSystem {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move {
            let segments = path_segments(path)?;
            let (tx, rx) = mpsc::channel(2);
            let skipped = Arc::new(AtomicU64::new(0));
            if segments.is_empty() {
                let entries: Vec<DirEntry> = self
                    .inner
                    .libraries(true)
                    .await?
                    .into_iter()
                    .filter(|library| !is_locked(library.collection_type))
                    .map(|library| {
                        entry(
                            encode_id(&library.id),
                            display_name(&library.name),
                            EntryKind::Directory,
                            None,
                            library.primary_image_tag,
                        )
                    })
                    .collect();
                self.inner.remember(&entries);
                let _ = tx.send(Ok(entries)).await;
                return Ok(DirEntries::from_receiver(rx, skipped));
            }
            // The first page is awaited here, so that a failure to connect or
            // sign in is the answer to `list` itself.
            let children = self.inner.children_of(&segments).await?;
            let mut seen = HashSet::new();
            let (first, mut next) = self.inner.page(path, &children, 0, &mut seen).await?;
            let _ = tx.send(Ok(first)).await;
            let inner = Arc::clone(&self.inner);
            let folder = path.to_string();
            let cancel = CancellationToken::new();
            let stop = cancel.clone();
            let handle = tokio::spawn(async move {
                while let Some(start) = next {
                    let page = tokio::select! {
                        _ = stop.cancelled() => return,
                        page = inner.page(&folder, &children, start, &mut seen) => page,
                    };
                    match page {
                        Ok((entries, after)) => {
                            next = after;
                            if tx.send(Ok(entries)).await.is_err() {
                                return;
                            }
                        }
                        Err(error) => {
                            let _ = tx.send(Err(error)).await;
                            return;
                        }
                    }
                }
            });
            Ok(DirEntries::new(rx, skipped, handle, cancel))
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(self.stat_entry(path))
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            path_segments(path)?;
            match parse_leaf(path) {
                Some(Leaf::Video { disc: true, .. }) => Err(ProtocolError::Unsupported(
                    "discs cannot be played from a server".into(),
                )),
                Some(Leaf::Video { item, version, .. }) => {
                    let (source, generation) = self.open_stream(&item, &version, None).await?;
                    Ok(Arc::new(ServerFile {
                        fs: self.clone(),
                        size: source.content_length(),
                        content_type: source.content_type().to_string(),
                        current: Mutex::new((source, generation)),
                        item,
                        version,
                    }) as Arc<dyn MediaSource>)
                }
                // Subtitle and image endpoints need not support byte ranges.
                Some(Leaf::Subtitle { .. } | Leaf::Image { .. }) => {
                    let bytes = self.read_small(path, MAX_SUBTITLE_BYTES).await?;
                    Ok(Arc::new(Whole(bytes)) as Arc<dyn MediaSource>)
                }
                _ => Err(ProtocolError::NotFound("not a file".into())),
            }
        })
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            path_segments(path)?;
            match parse_leaf(path) {
                Some(Leaf::Image { item, image }) => self.image(&item, image, max_bytes).await,
                Some(Leaf::Subtitle { item, .. }) => self.subtitle(path, &item, max_bytes).await,
                Some(Leaf::Video { .. }) => {
                    let file = self.open(path).await?;
                    let length = file.content_length();
                    if length > max_bytes {
                        return Err(ProtocolError::TooLarge("file is too large".into()));
                    }
                    file.read_at(0, length as usize).await
                }
                _ => Err(ProtocolError::NotFound("not a file".into())),
            }
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move {
            self.inner.libraries(true).await?;
            *lock(&self.inner.problem) = None;
            Ok(())
        })
    }
}

/// A file read whole when it was opened.
struct Whole(Bytes);

impl MediaSource for Whole {
    fn content_length(&self) -> u64 {
        self.0.len() as u64
    }

    fn content_type(&self) -> &str {
        "application/octet-stream"
    }

    fn max_parallel_reads(&self) -> usize {
        1
    }

    fn is_unreachable(&self) -> bool {
        false
    }

    fn network_changed(&self) {}

    fn reconnects(&self) -> (u64, Duration) {
        (0, Duration::ZERO)
    }

    fn silence_limit(&self) -> Option<Duration> {
        None
    }

    fn parallel_link(&self) -> Option<Arc<LinkState>> {
        None
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        let start = (offset.min(self.0.len() as u64)) as usize;
        let end = start.saturating_add(len).min(self.0.len());
        let bytes = self.0.slice(start..end);
        Box::pin(async move { Ok(bytes) })
    }
}

/// An original file on the server. A refused token is replaced and the read
/// repeated, so playback carries on.
struct ServerFile {
    fs: MediaServerFileSystem,
    item: String,
    version: String,
    size: u64,
    content_type: String,
    current: Mutex<(Arc<HttpMediaSource>, u64)>,
}

impl MediaSource for ServerFile {
    fn is_unreachable(&self) -> bool {
        self.source().is_unreachable()
    }

    fn network_changed(&self) {
        self.source().network_changed();
    }

    fn reconnects(&self) -> (u64, Duration) {
        self.source().reconnects()
    }

    fn silence_limit(&self) -> Option<Duration> {
        self.source().silence_limit()
    }

    fn parallel_link(&self) -> Option<Arc<LinkState>> {
        self.source().parallel_link()
    }

    fn max_parallel_reads(&self) -> usize {
        lock(&self.current).0.max_parallel_reads()
    }

    fn content_length(&self) -> u64 {
        self.size
    }

    fn content_type(&self) -> &str {
        &self.content_type
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            let (source, generation) = lock(&self.current).clone();
            match source.read_at(offset, len).await {
                Err(ProtocolError::Unauthorized) => {
                    let (source, generation) = self
                        .fs
                        .open_stream(&self.item, &self.version, Some(generation))
                        .await?;
                    if source.content_length() != self.size {
                        return Err(ProtocolError::SourceChanged);
                    }
                    *lock(&self.current) = (Arc::clone(&source), generation);
                    source.read_at(offset, len).await
                }
                other => other,
            }
        })
    }
}

impl ServerFile {
    fn source(&self) -> Arc<HttpMediaSource> {
        Arc::clone(&lock(&self.current).0)
    }
}

/// What a failed first sign-in tells the person adding the source.
fn connect_error(failure: ProtocolFailure, trusted: &[String]) -> SourceError {
    let error = match failure {
        ProtocolFailure::Certificate(info) => {
            return crate::connect::map_protocol_error(
                ProtocolError::CertificateUntrusted(info),
                trusted,
                None,
            )
        }
        ProtocolFailure::Keychain(error) => return error,
        ProtocolFailure::OtherServer => return SourceError::Server(ServerProblem::DifferentServer),
        ProtocolFailure::Server(error) => error,
    };
    if let Some(problem) = problem_of(&error) {
        return SourceError::Server(problem);
    }
    match error {
        MediaServerError::InvalidCredentials | MediaServerError::NotAuthenticated => {
            SourceError::WrongPassword
        }
        MediaServerError::Forbidden => SourceError::Server(ServerProblem::AccountDisabled),
        MediaServerError::CertificateChanged { presented, .. } => SourceError::CertificateChanged {
            expected: trusted.to_vec(),
            presented,
        },
        MediaServerError::PlaintextOnly => SourceError::Other,
        MediaServerError::Connection | MediaServerError::UntrustedCertificate => {
            SourceError::Offline
        }
        MediaServerError::InvalidAddress => SourceError::InvalidAddress {
            code: crate::error::AddressErrorCode::InvalidSyntax,
        },
        MediaServerError::Server { status } if status >= 500 || status == 429 => {
            SourceError::TemporarilyUnavailable
        }
        _ => SourceError::NotAServer,
    }
}
