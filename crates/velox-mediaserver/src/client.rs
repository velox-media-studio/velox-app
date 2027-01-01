//! HTTP implementation shared by the Jellyfin and Emby backends.

use crate::backend::Backend;
use crate::error::MediaServerError;
use crate::parse::{
    media_kind_wire, parse_bare_items, parse_current_user, parse_item, parse_libraries,
    parse_login, parse_page, parse_playback_info, parse_public_info, parse_quick_connect,
    parse_segments,
};
use crate::types::{
    ms_to_ticks, AllItemsPage, ClientOptions, ImageType, ItemPage, ItemQuery, LibraryPage,
    MediaItem, MediaKind, MediaSort, MediaTrack, MediaVersion, PlaybackDelivery, PlaybackMode,
    PlaybackPlan, PlaybackReport, PlaybackRequest, QueryDetail, QuickConnectChallenge,
    QuickConnectStatus, RequestSpec, ServerCapabilities, ServerInfo, Session, SortOrder,
    SubtitleRequest, TrackKind, TranscodeOptions, UnavailableSubtitle, DEFAULT_PAGE_SIZE,
    JELLYFIN_MIN_VERSION,
};
use crate::url_util::{
    address_changed, address_plan, encode_path_segment, endpoint_url, join_base_path,
    normalized_base_string, resolve_server_url, same_origin, strip_token_query, AddressPlan,
};
use crate::MediaServer;
use async_trait::async_trait;
use reqwest::header::{HeaderName, HeaderValue};
use reqwest::{Client as HttpClient, Method};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::Instant;
use tokio::sync::{watch, Mutex as AsyncMutex, Semaphore};
use url::Url;
use velox_protocol::tls::{
    build_client_config, hex_bytes, parse_fingerprint, TlsFailureRecorder, TlsVerification,
};

const MAX_CONCURRENT_REQUESTS: usize = 6;
const CROSS_ORIGIN_REDIRECT_MARKER: &str = "velox cross-origin redirect blocked";
const INSECURE_REDIRECT_MARKER: &str = "velox secure downgrade redirect blocked";

const DIRECT_CONTAINERS: &str = "mkv,mp4,m4v,mov,avi,wmv,flv,ts,m2ts,mts,webm,mpg,mpeg,mpegts,ogv,3gp,3g2,asf,vob,rm,rmvb,iso,m2v,divx,xvid,wtv,dvr-ms";
const DIRECT_VIDEO_CODECS: &str = "h264,hevc,h265,av1,vp8,vp9,mpeg2video,mpeg4,msmpeg4v3,wmv3,wmv2,vc1,flv1,theora,prores,dnxhd,rawvideo";
const DIRECT_AUDIO_CODECS: &str = "aac,ac3,eac3,dts,dtshd,truehd,flac,mp3,mp2,opus,vorbis,wma,wmapro,alac,pcm_s16le,pcm_s24le,pcm_s32le,pcm_f32le,pcm_bluray,pcm_dvd";
const LIST_FIELDS: &str = "Overview,MediaSources,MediaStreams,Chapters";
const LIBRARY_FIELDS: &str = "Overview,MediaSources,MediaStreams,ProviderIds,People,Genres,\
PremiereDate,DateCreated,OriginalTitle,CommunityRating,ProductionYear";

const GRAPHICAL_SUBTITLE_FORMATS: &[&str] = &[
    "pgs",
    "pgssub",
    "dvdsub",
    "dvbsub",
    "vobsub",
    "xsub",
    "hdmv_pgs_subtitle",
    "dvd_subtitle",
    "dvb_subtitle",
    "idx",
    "sup",
];

const TEXT_SUBTITLE_FORMATS: &[&str] = &[
    "srt", "subrip", "ass", "ssa", "vtt", "webvtt", "mov_text", "tx3g", "ttml", "dfxp", "sami",
    "smi", "sub", "microdvd", "jacosub", "mpl2", "pjs", "realtext", "stl", "lrc",
];

#[derive(Clone, Copy)]
enum AuthMode {
    WithSession,
    WithOptionalSession,
    NoToken,
}

pub(crate) struct ProbeOutcome {
    pub(crate) info: ServerInfo,
    pub(crate) backend: Backend,
    pub(crate) base_url: Url,
}

pub(crate) async fn probe_server(
    address: &str,
    options: &ClientOptions,
) -> Result<ProbeOutcome, MediaServerError> {
    let plan = address_plan(address)?;
    probe_plan(&plan, options).await
}

async fn probe_plan(
    plan: &AddressPlan,
    options: &ClientOptions,
) -> Result<ProbeOutcome, MediaServerError> {
    let (http, recorder) = build_probe_http_client(options)?;
    let mut errors: Vec<MediaServerError> = Vec::new();
    for candidate in &plan.candidates {
        let url = match join_base_path(candidate, "/System/Info/Public") {
            Ok(url) => url,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        let response = match http.get(url.clone()).send().await {
            Ok(response) => response,
            Err(error) => {
                errors.push(map_reqwest_error_for_url(error, &url, options, &recorder));
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            errors.push(map_status(status.as_u16(), false));
            continue;
        }
        let final_url = response.url().clone();
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                errors.push(map_reqwest_error_for_url(
                    error, &final_url, options, &recorder,
                ));
                continue;
            }
        };
        let value: Value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => {
                errors.push(MediaServerError::InvalidResponse);
                continue;
            }
        };
        let data = match parse_public_info(&value) {
            Ok(data) => data,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        let base_url = match base_url_from_probe_response(&final_url) {
            Ok(url) => url,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        if plan.input_scheme.is_none() && !plan.is_local && base_url.scheme() == "http" {
            return Err(MediaServerError::PlaintextOnly);
        }
        ensure_supported_version(data.backend, &data.version)?;
        let encrypted = base_url.scheme() == "https";
        let host_changed = address_changed(
            plan.input_scheme.as_deref(),
            &plan.original_host,
            plan.original_port,
            &base_url,
        );
        let info = ServerInfo {
            kind: data.backend.kind(),
            name: data.name,
            version: data.version,
            server_id: data.server_id,
            base_url: normalized_base_string(&base_url),
            encrypted,
            host_changed,
        };
        return Ok(ProbeOutcome {
            info,
            backend: data.backend,
            base_url,
        });
    }
    Err(pick_probe_error(errors))
}

/// Probes exactly one already-normalized base URL without trying other schemes,
/// hosts, or ports. Used when restoring a stored session.
pub(crate) async fn probe_exact_base_url(
    base_url: &Url,
    options: &ClientOptions,
) -> Result<ProbeOutcome, MediaServerError> {
    let (http, recorder) = build_probe_http_client(options)?;
    let url = join_base_path(base_url, "/System/Info/Public")?;
    let response = http
        .get(url.clone())
        .send()
        .await
        .map_err(|error| map_reqwest_error_for_url(error, &url, options, &recorder))?;
    let status = response.status();
    if !status.is_success() {
        return Err(map_status(status.as_u16(), false));
    }
    let final_url = response.url().clone();
    let bytes = response
        .bytes()
        .await
        .map_err(|error| map_reqwest_error_for_url(error, &final_url, options, &recorder))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| MediaServerError::InvalidResponse)?;
    let data = parse_public_info(&value)?;
    let final_base = base_url_from_probe_response(&final_url)?;
    ensure_supported_version(data.backend, &data.version)?;
    let encrypted = final_base.scheme() == "https";
    let host_changed = address_changed(
        Some(base_url.scheme()),
        base_url.host_str().unwrap_or(""),
        base_url.port(),
        &final_base,
    );
    let info = ServerInfo {
        kind: data.backend.kind(),
        name: data.name,
        version: data.version,
        server_id: data.server_id,
        base_url: normalized_base_string(&final_base),
        encrypted,
        host_changed,
    };
    Ok(ProbeOutcome {
        info,
        backend: data.backend,
        base_url: final_base,
    })
}

fn base_url_from_probe_response(response_url: &Url) -> Result<Url, MediaServerError> {
    let mut base = response_url.clone();
    base.set_query(None);
    base.set_fragment(None);
    let path = base.path().trim_end_matches('/').to_string();
    let suffix = "/System/Info/Public";
    let stripped = if let Some(value) = path.strip_suffix(suffix) {
        value.to_string()
    } else {
        path
    };
    if stripped.is_empty() {
        base.set_path("/");
    } else {
        base.set_path(&stripped);
    }
    Ok(base)
}

fn leading_digits(part: &str) -> Option<u64> {
    let digits: String = part
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u64>().ok()
}

fn version_tuple(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.');
    let major = leading_digits(parts.next()?)?;
    let minor = parts.next().and_then(leading_digits).unwrap_or(0);
    let patch = parts.next().and_then(leading_digits).unwrap_or(0);
    Some((major, minor, patch))
}

fn ensure_supported_version(backend: Backend, version: &str) -> Result<(), MediaServerError> {
    if backend == Backend::Jellyfin {
        if let (Some(current), Some(minimum)) =
            (version_tuple(version), version_tuple(JELLYFIN_MIN_VERSION))
        {
            if current < minimum {
                return Err(MediaServerError::UnsupportedServerVersion {
                    current: version.to_string(),
                    minimum: JELLYFIN_MIN_VERSION.to_string(),
                });
            }
        }
    }
    Ok(())
}

fn pick_probe_error(errors: Vec<MediaServerError>) -> MediaServerError {
    if errors.is_empty() {
        return MediaServerError::InvalidAddress;
    }
    let priority = |error: &MediaServerError| match error {
        MediaServerError::UntrustedCertificate | MediaServerError::CertificateChanged { .. } => 0,
        MediaServerError::Timeout => 1,
        MediaServerError::InvalidResponse => 2,
        MediaServerError::Unsupported => 3,
        MediaServerError::UnsupportedServerVersion { .. } => 3,
        MediaServerError::Server { .. } => 4,
        MediaServerError::Forbidden => 5,
        MediaServerError::NotAuthenticated => 6,
        MediaServerError::InvalidCredentials => 7,
        MediaServerError::NotFound => 8,
        MediaServerError::PlaintextOnly => 9,
        MediaServerError::CrossOriginRedirect => 10,
        MediaServerError::InsecureRedirect => 11,
        MediaServerError::InvalidIdentifier => 12,
        MediaServerError::Connection => 13,
        MediaServerError::InvalidAddress => 14,
        MediaServerError::AddressChanged { .. } => 15,
    };
    let mut best = errors[0].clone();
    let mut best_priority = priority(&best);
    for error in errors.iter().skip(1) {
        let current = priority(error);
        if current < best_priority {
            best = error.clone();
            best_priority = current;
        }
    }
    best
}

fn tls_verification(options: &ClientOptions) -> Result<TlsVerification, MediaServerError> {
    if let Some(pin) = options.pinned_cert_sha256.as_deref() {
        let bytes = parse_fingerprint(pin).map_err(|_| MediaServerError::InvalidAddress)?;
        return Ok(TlsVerification::Pinned(bytes));
    }
    if options.allow_invalid_certs {
        return Ok(TlsVerification::DangerAcceptInvalid);
    }
    Ok(TlsVerification::System)
}

fn build_probe_http_client(
    options: &ClientOptions,
) -> Result<(HttpClient, Arc<TlsFailureRecorder>), MediaServerError> {
    let recorder = Arc::new(TlsFailureRecorder::new());
    let tls = build_client_config(tls_verification(options)?, Arc::clone(&recorder), &[])
        .map_err(|_| MediaServerError::InvalidAddress)?;
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        if attempt.url().scheme() == "http"
            && attempt
                .previous()
                .iter()
                .any(|previous| previous.scheme() == "https")
        {
            return attempt.error(INSECURE_REDIRECT_MARKER);
        }
        attempt.follow()
    });
    let client = HttpClient::builder()
        .connect_timeout(options.connect_timeout)
        .timeout(options.request_timeout)
        .use_preconfigured_tls(tls)
        .pool_idle_timeout(Some(std::time::Duration::from_secs(1)))
        .referer(false)
        .redirect(policy)
        .build()
        .map_err(|_| MediaServerError::InvalidAddress)?;
    Ok((client, recorder))
}

fn build_http_client(
    options: &ClientOptions,
    base_url: &Url,
) -> Result<(HttpClient, Arc<TlsFailureRecorder>), MediaServerError> {
    let recorder = Arc::new(TlsFailureRecorder::new());
    let tls = build_client_config(tls_verification(options)?, Arc::clone(&recorder), &[])
        .map_err(|_| MediaServerError::InvalidAddress)?;
    let allowed_base = base_url.clone();
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        if same_origin(&allowed_base, attempt.url()) {
            attempt.follow()
        } else {
            attempt.error(CROSS_ORIGIN_REDIRECT_MARKER)
        }
    });
    let client = HttpClient::builder()
        .connect_timeout(options.connect_timeout)
        .timeout(options.request_timeout)
        .use_preconfigured_tls(tls)
        .pool_idle_timeout(Some(std::time::Duration::from_secs(1)))
        .referer(false)
        .redirect(policy)
        .build()
        .map_err(|_| MediaServerError::InvalidAddress)?;
    Ok((client, recorder))
}

fn map_status(status: u16, is_login: bool) -> MediaServerError {
    match status {
        401 if is_login => MediaServerError::InvalidCredentials,
        400 if is_login => MediaServerError::InvalidCredentials,
        401 => MediaServerError::NotAuthenticated,
        403 => MediaServerError::Forbidden,
        404 => MediaServerError::NotFound,
        other => MediaServerError::Server { status: other },
    }
}

fn map_reqwest_error_for_url(
    error: reqwest::Error,
    url: &Url,
    options: &ClientOptions,
    recorder: &TlsFailureRecorder,
) -> MediaServerError {
    let error = error.without_url();
    if error.is_timeout() {
        return MediaServerError::Timeout;
    }
    if error.is_redirect() || error_chain_contains(&error, CROSS_ORIGIN_REDIRECT_MARKER) {
        if error_chain_contains(&error, CROSS_ORIGIN_REDIRECT_MARKER) {
            return MediaServerError::CrossOriginRedirect;
        }
        if error_chain_contains(&error, INSECURE_REDIRECT_MARKER) {
            return MediaServerError::InsecureRedirect;
        }
        return MediaServerError::Connection;
    }
    if error_chain_contains(&error, INSECURE_REDIRECT_MARKER) {
        return MediaServerError::InsecureRedirect;
    }
    if let Some(presented) = recorder.take_for_url(url) {
        if let Some(pin) = options.pinned_cert_sha256.as_deref() {
            let expected = parse_fingerprint(pin)
                .map(|bytes| hex_bytes(&bytes))
                .unwrap_or_else(|_| pin.to_string());
            return MediaServerError::CertificateChanged {
                expected,
                presented,
            };
        }
        return MediaServerError::UntrustedCertificate;
    }
    if is_certificate_error(&error) {
        MediaServerError::UntrustedCertificate
    } else {
        MediaServerError::Connection
    }
}

fn error_chain_contains(error: &(dyn std::error::Error + 'static), needle: &str) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(source) = current {
        if source.to_string().contains(needle) {
            return true;
        }
        current = source.source();
    }
    false
}

fn is_certificate_error(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(source) = current {
        let text = source.to_string().to_ascii_lowercase();
        if text.contains("certificate")
            || text.contains("unknownissuer")
            || text.contains("unknown issuer")
            || text.contains("notvalidforname")
            || text.contains("invalid peer cert")
            || text.contains("peer certificate")
            || text.contains("certerror")
        {
            return true;
        }
        current = source.source();
    }
    false
}

struct ActiveQuickConnect {
    secret: String,
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct QuickConnectState {
    active: Option<ActiveQuickConnect>,
    cancelled: Option<String>,
}

async fn wait_for_cancel(receiver: &mut watch::Receiver<bool>) -> bool {
    if *receiver.borrow() {
        return true;
    }
    loop {
        if receiver.changed().await.is_err() {
            return true;
        }
        if *receiver.borrow() {
            return true;
        }
    }
}

pub(crate) struct ServerClient {
    backend: Backend,
    info: ServerInfo,
    base_url: Url,
    options: ClientOptions,
    http: HttpClient,
    tls_recorder: Arc<TlsFailureRecorder>,
    semaphore: Arc<Semaphore>,
    pace: AsyncMutex<Option<Instant>>,
    session: RwLock<Option<Session>>,
    capabilities: RwLock<ServerCapabilities>,
    session_epoch: AtomicU64,
    quick: StdMutex<QuickConnectState>,
}

impl ServerClient {
    pub(crate) fn new(
        backend: Backend,
        info: ServerInfo,
        base_url: Url,
        options: ClientOptions,
        session: Option<Session>,
    ) -> Result<Self, MediaServerError> {
        let (http, tls_recorder) = build_http_client(&options, &base_url)?;
        let capabilities = base_capabilities(backend);
        Ok(Self {
            backend,
            info,
            base_url,
            options,
            http,
            tls_recorder,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            pace: AsyncMutex::new(None),
            session: RwLock::new(session),
            capabilities: RwLock::new(capabilities),
            session_epoch: AtomicU64::new(0),
            quick: StdMutex::new(QuickConnectState::default()),
        })
    }

    fn session_snapshot(&self) -> (Option<Session>, u64) {
        let guard = match self.session.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        (guard.clone(), self.session_epoch.load(Ordering::SeqCst))
    }

    fn require_session(&self) -> Result<Session, MediaServerError> {
        self.session().ok_or(MediaServerError::NotAuthenticated)
    }

    fn capabilities_snapshot(&self) -> ServerCapabilities {
        match self.capabilities.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    fn update_capabilities_after_login(&self, transcoding_allowed: Option<bool>) {
        let mut capabilities = base_capabilities(self.backend);
        if let Some(false) = transcoding_allowed {
            capabilities.transcoding = false;
            capabilities.hls_transcoding = false;
        }
        match self.capabilities.write() {
            Ok(mut guard) => *guard = capabilities,
            Err(poisoned) => *poisoned.into_inner() = capabilities,
        }
    }

    fn commit_login_session(
        &self,
        session: Session,
        transcoding_allowed: Option<bool>,
        expected_epoch: u64,
    ) -> Result<(), MediaServerError> {
        let mut guard = match self.session.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if self.session_epoch.load(Ordering::SeqCst) != expected_epoch {
            return Err(MediaServerError::NotAuthenticated);
        }
        *guard = Some(session);
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        drop(guard);
        self.update_capabilities_after_login(transcoding_allowed);
        self.clear_quick_connect_state();
        Ok(())
    }

    fn clear_session_state(&self) {
        let mut guard = match self.session.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = None;
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        drop(guard);
        match self.capabilities.write() {
            Ok(mut capabilities) => *capabilities = base_capabilities(self.backend),
            Err(poisoned) => *poisoned.into_inner() = base_capabilities(self.backend),
        }
        self.clear_quick_connect_state();
    }

    fn clear_quick_connect_state(&self) {
        let mut guard = match self.quick.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(active) = guard.active.take() {
            let _ = active.cancel.send(true);
        }
        guard.cancelled = None;
    }

    fn quick_receiver(&self, secret: &str) -> Option<watch::Receiver<bool>> {
        let guard = match self.quick.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.cancelled.as_deref() == Some(secret) {
            return None;
        }
        let active = guard.active.as_ref()?;
        if active.secret != secret {
            return None;
        }
        Some(active.cancel.subscribe())
    }

    fn quick_is_current(&self, secret: &str) -> bool {
        let guard = match self.quick.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.cancelled.as_deref() != Some(secret)
            && guard
                .active
                .as_ref()
                .is_some_and(|active| active.secret == secret)
    }

    fn quick_clear_active(&self, secret: &str) {
        let mut guard = match self.quick.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard
            .active
            .as_ref()
            .is_some_and(|active| active.secret == secret)
        {
            if let Some(active) = guard.active.take() {
                let _ = active.cancel.send(true);
            }
        }
    }

    fn auth_context(
        &self,
        mode: AuthMode,
    ) -> Result<(Option<Session>, bool, u64), MediaServerError> {
        match mode {
            AuthMode::WithSession => {
                let (session, epoch) = self.session_snapshot();
                let session = session.ok_or(MediaServerError::NotAuthenticated)?;
                Ok((Some(session), true, epoch))
            }
            AuthMode::WithOptionalSession => {
                let (session, epoch) = self.session_snapshot();
                let include_token = session.is_some();
                Ok((session, include_token, epoch))
            }
            AuthMode::NoToken => Ok((None, false, 0)),
        }
    }

    fn ensure_session_epoch(&self, expected_epoch: u64) -> Result<(), MediaServerError> {
        let (_, current_epoch) = self.session_snapshot();
        if current_epoch == expected_epoch {
            Ok(())
        } else {
            Err(MediaServerError::NotAuthenticated)
        }
    }

    async fn reserve_request_slot(&self) {
        if self.options.request_interval.is_zero() {
            return;
        }
        let slot = {
            let mut guard = self.pace.lock().await;
            let now = Instant::now();
            let slot = match *guard {
                Some(previous) => {
                    let candidate = previous + self.options.request_interval;
                    if candidate > now {
                        candidate
                    } else {
                        now
                    }
                }
                None => now,
            };
            *guard = Some(slot);
            slot
        };
        let now = Instant::now();
        if slot > now {
            tokio::time::sleep(slot - now).await;
        }
    }

    async fn request_bytes(
        &self,
        method: Method,
        path: &str,
        query: Vec<(String, String)>,
        body: Option<&Value>,
        mode: AuthMode,
    ) -> Result<Vec<u8>, MediaServerError> {
        let (session, include_token, epoch) = self.auth_context(mode)?;
        let finalized_query = self.backend.finalize_query(query);
        let url = endpoint_url(&self.base_url, path, &finalized_query)?;
        let headers = self
            .backend
            .auth_headers(&self.options, session.as_ref(), include_token);

        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| MediaServerError::Connection)?;
        self.reserve_request_slot().await;

        let mut request = self.http.request(method, url.clone());
        for (name, value) in headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| MediaServerError::InvalidResponse)?;
            let header_value =
                HeaderValue::from_str(&value).map_err(|_| MediaServerError::InvalidResponse)?;
            request = request.header(header_name, header_value);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|error| {
            map_reqwest_error_for_url(error, &url, &self.options, &self.tls_recorder)
        })?;
        if include_token {
            self.ensure_session_epoch(epoch)?;
        }
        let status = response.status();
        if !status.is_success() {
            return Err(map_status(
                status.as_u16(),
                matches!(mode, AuthMode::NoToken),
            ));
        }
        let final_url = response.url().clone();
        let bytes = response.bytes().await.map_err(|error| {
            map_reqwest_error_for_url(error, &final_url, &self.options, &self.tls_recorder)
        })?;
        if include_token {
            self.ensure_session_epoch(epoch)?;
        }
        Ok(bytes.to_vec())
    }

    async fn request_json(
        &self,
        method: Method,
        path: &str,
        query: Vec<(String, String)>,
        body: Option<&Value>,
        mode: AuthMode,
    ) -> Result<Value, MediaServerError> {
        let bytes = self.request_bytes(method, path, query, body, mode).await?;
        if bytes.is_empty() {
            return Err(MediaServerError::InvalidResponse);
        }
        serde_json::from_slice(&bytes).map_err(|_| MediaServerError::InvalidResponse)
    }

    async fn request_empty(
        &self,
        method: Method,
        path: &str,
        query: Vec<(String, String)>,
        body: Option<&Value>,
        mode: AuthMode,
    ) -> Result<(), MediaServerError> {
        self.request_bytes(method, path, query, body, mode).await?;
        Ok(())
    }

    pub(crate) async fn refresh_current_user(&self) -> Result<(), MediaServerError> {
        let session = self.require_session()?;
        let path = self.backend.current_user_request(&session.user_id)?;
        let value = self
            .request_json(Method::GET, &path, Vec::new(), None, AuthMode::WithSession)
            .await?;
        let user = parse_current_user(&value)?;
        self.update_capabilities_after_login(user.video_transcoding_allowed);
        let _ = (user.user_id, user.username);
        Ok(())
    }

    fn direct_device_profile() -> Value {
        json!({
            "Name": "Velox",
            "MaxStreamingBitrate": 120_000_000,
            "DirectPlayProfiles": [
                {
                    "Container": DIRECT_CONTAINERS,
                    "Type": "Video",
                    "VideoCodec": DIRECT_VIDEO_CODECS,
                    "AudioCodec": DIRECT_AUDIO_CODECS
                },
                {
                    "Container": "mp3,flac,aac,m4a,ogg,opus,wav,wma,alac",
                    "Type": "Audio",
                    "AudioCodec": DIRECT_AUDIO_CODECS
                }
            ],
            "TranscodingProfiles": [],
            "SubtitleProfiles": subtitle_profiles()
        })
    }

    fn transcode_device_profile(options: &TranscodeOptions) -> Value {
        let mut profile = json!({
            "Name": "Velox",
            "DirectPlayProfiles": [],
            "TranscodingProfiles": [
                {
                    "Container": "ts",
                    "Type": "Video",
                    "VideoCodec": "h264,hevc",
                    "AudioCodec": "aac,ac3,eac3",
                    "Protocol": "hls",
                    "Context": "Streaming",
                    "MaxAudioChannels": "6"
                },
                {
                    "Container": "ts",
                    "Type": "Audio",
                    "AudioCodec": "aac,ac3,eac3",
                    "Protocol": "hls",
                    "Context": "Streaming",
                    "MaxAudioChannels": "6"
                }
            ],
            "SubtitleProfiles": subtitle_profiles()
        });
        if let Some(bitrate) = options.max_bitrate_bps {
            if let Some(object) = profile.as_object_mut() {
                object.insert("MaxStreamingBitrate".to_string(), json!(bitrate));
            }
        }
        let mut conditions = Vec::new();
        if let Some(width) = options.max_width {
            conditions.push(json!({
                "Condition": "LessThanEqual",
                "Property": "Width",
                "Value": width.to_string(),
                "IsRequired": true
            }));
        }
        if let Some(height) = options.max_height {
            conditions.push(json!({
                "Condition": "LessThanEqual",
                "Property": "Height",
                "Value": height.to_string(),
                "IsRequired": true
            }));
        }
        if !conditions.is_empty() {
            if let Some(object) = profile.as_object_mut() {
                object.insert(
                    "CodecProfiles".to_string(),
                    json!([{
                        "Type": "Video",
                        "Conditions": conditions
                    }]),
                );
            }
        }
        profile
    }

    fn external_subtitles(
        &self,
        session: &Session,
        item_id: &str,
        version: &MediaVersion,
    ) -> Result<(Vec<SubtitleRequest>, Vec<UnavailableSubtitle>), MediaServerError> {
        let media_source_id = if version.id.is_empty() {
            item_id.to_string()
        } else {
            version.id.clone()
        };
        let auth_headers = self
            .backend
            .auth_headers(&self.options, Some(session), true);
        let mut requests = Vec::new();
        let mut unavailable = Vec::new();
        for track in &version.tracks {
            if track.kind != TrackKind::Subtitle {
                continue;
            }
            if !track.is_external && track.delivery_url().is_none() {
                continue;
            }
            let resolved = if let Some(delivery_url) = track.delivery_url() {
                resolve_server_url(&self.base_url, delivery_url)?
            } else {
                let format = if track.is_text_subtitle {
                    Some(subtitle_format(track.codec.as_deref()))
                } else {
                    graphical_subtitle_format(track.codec.as_deref())
                };
                let Some(format) = format else {
                    unavailable.push(UnavailableSubtitle {
                        media_source_id: media_source_id.clone(),
                        stream_index: track.index,
                        language: track.language.clone(),
                        title: track.title.clone(),
                        format: track.codec.clone(),
                    });
                    continue;
                };
                let path = self.backend.subtitle_fallback_path(
                    item_id,
                    &media_source_id,
                    track.index,
                    format,
                )?;
                crate::url_util::ResolvedServerUrl {
                    url: join_base_path(&self.base_url, &path)?,
                    same_origin: true,
                    raw_absolute: None,
                }
            };
            let (url, headers) = if resolved.same_origin {
                let mut url = resolved.url;
                strip_token_query(&mut url);
                (url.to_string(), auth_headers.clone())
            } else {
                let url = match resolved.raw_absolute {
                    Some(raw) => raw,
                    None => resolved.url.to_string(),
                };
                (url, Vec::new())
            };
            requests.push(SubtitleRequest {
                media_source_id: media_source_id.clone(),
                stream_index: track.index,
                language: track.language.clone(),
                title: track.title.clone(),
                format: track.codec.clone(),
                request: RequestSpec { url, headers },
            });
        }
        Ok((requests, unavailable))
    }

    async fn fetch_segments(
        &self,
        item_id: &str,
    ) -> (
        Option<crate::types::TimeRange>,
        Option<crate::types::TimeRange>,
    ) {
        if !self.capabilities_snapshot().media_segments || !self.backend.media_segments_supported()
        {
            return (None, None);
        }
        let path = match self.backend.media_segments_path(item_id) {
            Ok(path) => path,
            Err(_) => return (None, None),
        };
        match self
            .request_json(Method::GET, &path, Vec::new(), None, AuthMode::WithSession)
            .await
        {
            Ok(value) => parse_segments(&value),
            Err(_) => (None, None),
        }
    }

    async fn send_report(
        &self,
        path: &str,
        report: &PlaybackReport,
        kind: ReportKind,
    ) -> Result<(), MediaServerError> {
        let mut body = serde_json::Map::new();
        body.insert("ItemId".to_string(), json!(report.item_id));
        if let Some(media_source_id) = &report.media_source_id {
            body.insert("MediaSourceId".to_string(), json!(media_source_id));
        }
        if let Some(play_session_id) = &report.play_session_id {
            body.insert("PlaySessionId".to_string(), json!(play_session_id));
        }
        body.insert(
            "PositionTicks".to_string(),
            json!(ms_to_ticks(report.position_ms)),
        );
        match kind {
            ReportKind::Start | ReportKind::Progress => {
                body.insert("IsPaused".to_string(), json!(report.is_paused));
                body.insert("PlayMethod".to_string(), json!(report.play_method.as_str()));
                body.insert("CanSeek".to_string(), json!(true));
                if let Some(index) = report.audio_stream_index {
                    body.insert("AudioStreamIndex".to_string(), json!(index));
                }
                if let Some(index) = report.subtitle_stream_index {
                    body.insert("SubtitleStreamIndex".to_string(), json!(index));
                }
            }
            ReportKind::Stopped => {
                body.insert("Failed".to_string(), json!(false));
            }
        }
        let body_value = Value::Object(body);
        self.request_empty(
            Method::POST,
            path,
            Vec::new(),
            Some(&body_value),
            AuthMode::WithSession,
        )
        .await
    }
}

enum ReportKind {
    Start,
    Progress,
    Stopped,
}

fn base_capabilities(backend: Backend) -> ServerCapabilities {
    match backend {
        Backend::Jellyfin => ServerCapabilities {
            quick_connect: true,
            transcoding: true,
            hls_transcoding: true,
            media_segments: true,
            playback_reporting: true,
            mark_played: true,
            multi_version: true,
            image_resizing: true,
        },
        Backend::Emby => ServerCapabilities {
            quick_connect: false,
            transcoding: true,
            hls_transcoding: true,
            media_segments: false,
            playback_reporting: true,
            mark_played: true,
            multi_version: true,
            image_resizing: true,
        },
    }
}

fn subtitle_profiles() -> Value {
    let mut profiles = Vec::new();
    for format in GRAPHICAL_SUBTITLE_FORMATS {
        profiles.push(json!({ "Format": format, "Method": "Encode" }));
    }
    for format in TEXT_SUBTITLE_FORMATS {
        profiles.push(json!({ "Format": format, "Method": "External" }));
    }
    Value::Array(profiles)
}

fn subtitle_format(codec: Option<&str>) -> &'static str {
    match codec.map(|value| value.to_ascii_lowercase()).as_deref() {
        Some("vtt") | Some("webvtt") => "vtt",
        Some("ass") | Some("ssa") => "ass",
        Some("subrip") | Some("srt") => "srt",
        Some("ttml") | Some("dfxp") => "ttml",
        Some("mov_text") | Some("tx3g") => "srt",
        _ => "srt",
    }
}

// Jellyfin's subtitle endpoint serves raw PGS via `pgssub` and raw VobSub
// extractions via `dvdsub`/`vobsub`; other bitmap subtitle formats cannot be
// fetched as standalone streams and are reported as unavailable.
fn graphical_subtitle_format(codec: Option<&str>) -> Option<&'static str> {
    let lower = codec?.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|character| *character != '_' && *character != '-')
        .collect();
    if compact.contains("pgs") || compact == "sup" {
        Some("pgssub")
    } else if compact.contains("vobsub") || compact.contains("dvdsub") {
        Some("dvdsub")
    } else {
        None
    }
}

/// Seconds since 1970 as the UTC date and time both servers read.
fn date_time(epoch_sec: i64) -> String {
    let days = epoch_sec.div_euclid(86_400);
    let seconds = epoch_sec.rem_euclid(86_400);
    // The Gregorian date of a day number.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted - era * 146_097;
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = (shifted_month + 2) % 12 + 1;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds % 3600 / 60,
        seconds % 60
    )
}

fn item_query_pairs(backend: Backend, query: &ItemQuery) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if query.start_index > 0 {
        pairs.push(("startIndex".to_string(), query.start_index.to_string()));
    }
    let limit = match query.limit {
        Some(0) | None => DEFAULT_PAGE_SIZE,
        Some(limit) => limit,
    };
    pairs.push(("limit".to_string(), limit.to_string()));
    pairs.push(("recursive".to_string(), query.recursive.to_string()));
    if !query.ids.is_empty() {
        pairs.push(("ids".to_string(), query.ids.join(",")));
    }
    if let Some(parent_id) = &query.parent_id {
        pairs.push(("parentId".to_string(), parent_id.clone()));
    }
    if !query.kinds.is_empty() {
        let kinds: Vec<&str> = query
            .kinds
            .iter()
            .filter_map(|kind| media_kind_wire(*kind))
            .collect();
        if !kinds.is_empty() {
            pairs.push(("includeItemTypes".to_string(), kinds.join(",")));
        }
    }
    if let Some(watched) = query.watched {
        let filter = if watched { "IsPlayed" } else { "IsUnplayed" };
        pairs.push(("filters".to_string(), filter.to_string()));
    }
    if query.resumable {
        pairs.push(("filters".to_string(), "IsResumable".to_string()));
    }
    if let Some(genre) = &query.genre {
        pairs.push(("genres".to_string(), genre.clone()));
    }
    if let Some(year) = query.year {
        pairs.push(("years".to_string(), year.to_string()));
    }
    if let Some(search_term) = &query.search_term {
        pairs.push(("searchTerm".to_string(), search_term.clone()));
    }
    let order_wire = match query.sort_order.unwrap_or(SortOrder::Ascending) {
        SortOrder::Ascending => "Ascending",
        SortOrder::Descending => "Descending",
    };
    match query.sort_by {
        Some(sort_by) => {
            pairs.push(("sortBy".to_string(), sort_wire(sort_by).to_string()));
            pairs.push(("sortOrder".to_string(), order_wire.to_string()));
        }
        None => {
            pairs.push(("sortBy".to_string(), "SortName,ProductionYear".to_string()));
            pairs.push((
                "sortOrder".to_string(),
                format!("{order_wire},{order_wire}"),
            ));
        }
    }
    if let Some(since) = query.min_date_saved_epoch_sec {
        pairs.push(("minDateLastSaved".to_string(), date_time(since)));
    }
    let (fields, extras) = match query.detail {
        QueryDetail::Browse => (LIST_FIELDS, true),
        QueryDetail::Library | QueryDetail::LibraryNoPeople => (LIBRARY_FIELDS, true),
        QueryDetail::IdsOnly => ("", false),
        // Emby leaves the date out unless asked.
        QueryDetail::UserData => match backend {
            Backend::Jellyfin => ("", false),
            Backend::Emby => ("UserDataLastPlayedDate,UserDataPlayCount", false),
        },
    };
    let fields = match query.detail {
        QueryDetail::LibraryNoPeople => fields.replace("People,", ""),
        _ => fields.to_string(),
    };
    pairs.push(("fields".to_string(), fields));
    let user_data = extras || query.detail == QueryDetail::UserData;
    pairs.push(("enableUserData".to_string(), user_data.to_string()));
    pairs.push(("enableImages".to_string(), extras.to_string()));
    pairs
}

fn sort_wire(sort: MediaSort) -> &'static str {
    match sort {
        MediaSort::Name => "SortName",
        MediaSort::DateCreated => "DateCreated",
        MediaSort::PremiereDate => "PremiereDate",
        MediaSort::ProductionYear => "ProductionYear",
        MediaSort::Runtime => "Runtime",
        MediaSort::Random => "Random",
        MediaSort::DatePlayed => "DatePlayed",
        MediaSort::PlayCount => "PlayCount",
        MediaSort::CommunityRating => "CommunityRating",
        MediaSort::CriticRating => "CriticRating",
        MediaSort::SeriesSortName => "SeriesSortName",
    }
}

#[async_trait]
impl MediaServer for ServerClient {
    fn server_info(&self) -> &ServerInfo {
        &self.info
    }

    fn session(&self) -> Option<Session> {
        self.session_snapshot().0
    }

    fn capabilities(&self) -> ServerCapabilities {
        self.capabilities_snapshot()
    }

    async fn login(&self, username: &str, password: &str) -> Result<Session, MediaServerError> {
        let (_, start_epoch) = self.session_snapshot();
        let body = json!({
            "Username": username,
            "Pw": password,
        });
        let bytes = self
            .request_bytes(
                Method::POST,
                self.backend.login_path(),
                Vec::new(),
                Some(&body),
                AuthMode::NoToken,
            )
            .await?;
        if bytes.is_empty() {
            return Err(MediaServerError::InvalidResponse);
        }
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| MediaServerError::InvalidResponse)?;
        let base_url = normalized_base_string(&self.base_url);
        let data = parse_login(
            &value,
            Some(&self.info.server_id),
            username,
            &self.options.device_id,
            &base_url,
        )?;
        self.commit_login_session(
            data.session.clone(),
            data.video_transcoding_allowed,
            start_epoch,
        )?;
        Ok(data.session)
    }

    async fn logout(&self) -> Result<(), MediaServerError> {
        let (session, _) = self.session_snapshot();
        if session.is_none() {
            return Err(MediaServerError::NotAuthenticated);
        }
        let result = self
            .request_empty(
                Method::POST,
                self.backend.logout_path(),
                Vec::new(),
                None,
                AuthMode::WithSession,
            )
            .await;
        self.clear_session_state();
        match result {
            Ok(()) => Ok(()),
            Err(MediaServerError::NotAuthenticated) => Ok(()),
            Err(error) => Err(error),
        }
    }

    async fn quick_connect_begin(&self) -> Result<QuickConnectChallenge, MediaServerError> {
        if !self.backend.quick_connect_supported() {
            return Err(MediaServerError::Unsupported);
        }
        let value = match self
            .request_json(
                Method::POST,
                self.backend.quick_connect_initiate_path(),
                Vec::new(),
                None,
                AuthMode::WithOptionalSession,
            )
            .await
        {
            Ok(value) => value,
            Err(MediaServerError::NotAuthenticated) if self.session().is_none() => {
                return Err(MediaServerError::Unsupported);
            }
            Err(error) => return Err(error),
        };
        let (code, secret, _) = parse_quick_connect(&value);
        if code.is_empty() || secret.is_empty() {
            return Err(MediaServerError::InvalidResponse);
        }
        let (cancel, _) = watch::channel(false);
        {
            let mut guard = match self.quick.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(previous) = guard.active.take() {
                let _ = previous.cancel.send(true);
            }
            guard.cancelled = None;
            guard.active = Some(ActiveQuickConnect {
                secret: secret.clone(),
                cancel,
            });
        }
        Ok(QuickConnectChallenge {
            code,
            secret,
            created_at: Instant::now(),
        })
    }

    async fn quick_connect_poll(
        &self,
        challenge: &QuickConnectChallenge,
    ) -> Result<QuickConnectStatus, MediaServerError> {
        if !self.backend.quick_connect_supported() {
            return Err(MediaServerError::Unsupported);
        }
        let Some(mut cancel_rx) = self.quick_receiver(&challenge.secret) else {
            return Ok(QuickConnectStatus::Cancelled);
        };
        if challenge.created_at.elapsed() > self.options.quick_connect_timeout {
            self.quick_clear_active(&challenge.secret);
            return Ok(QuickConnectStatus::Expired);
        }
        let query = vec![("secret".to_string(), challenge.secret.clone())];
        let connect_future = self.request_json(
            Method::GET,
            self.backend.quick_connect_connect_path(),
            query,
            None,
            AuthMode::WithOptionalSession,
        );
        tokio::pin!(connect_future);
        let value = tokio::select! {
            result = &mut connect_future => match result {
                Ok(value) => value,
                Err(MediaServerError::NotFound) => {
                    self.quick_clear_active(&challenge.secret);
                    return Ok(QuickConnectStatus::Expired);
                }
                Err(error) => return Err(error),
            },
            _ = wait_for_cancel(&mut cancel_rx) => return Ok(QuickConnectStatus::Cancelled),
        };
        if !self.quick_is_current(&challenge.secret) {
            return Ok(QuickConnectStatus::Cancelled);
        }
        let (_, _, authenticated) = parse_quick_connect(&value);
        if !authenticated {
            return Ok(QuickConnectStatus::Pending);
        }
        let (_, auth_epoch) = self.session_snapshot();
        let body = json!({ "Secret": challenge.secret });
        let auth_future = self.request_bytes(
            Method::POST,
            self.backend.quick_connect_auth_path(),
            Vec::new(),
            Some(&body),
            AuthMode::NoToken,
        );
        tokio::pin!(auth_future);
        let bytes = tokio::select! {
            result = &mut auth_future => result?,
            _ = wait_for_cancel(&mut cancel_rx) => return Ok(QuickConnectStatus::Cancelled),
        };
        if !self.quick_is_current(&challenge.secret) {
            return Ok(QuickConnectStatus::Cancelled);
        }
        if bytes.is_empty() {
            return Err(MediaServerError::InvalidResponse);
        }
        let auth_value: Value =
            serde_json::from_slice(&bytes).map_err(|_| MediaServerError::InvalidResponse)?;
        let base_url = normalized_base_string(&self.base_url);
        let data = parse_login(
            &auth_value,
            Some(&self.info.server_id),
            "",
            &self.options.device_id,
            &base_url,
        )?;
        self.quick_clear_active(&challenge.secret);
        self.commit_login_session(
            data.session.clone(),
            data.video_transcoding_allowed,
            auth_epoch,
        )?;
        Ok(QuickConnectStatus::Authorized(data.session))
    }

    fn quick_connect_cancel(&self, challenge: &QuickConnectChallenge) {
        let mut guard = match self.quick.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard
            .active
            .as_ref()
            .is_some_and(|active| active.secret == challenge.secret)
        {
            if let Some(active) = guard.active.take() {
                let _ = active.cancel.send(true);
            }
            guard.cancelled = Some(challenge.secret.clone());
        }
    }

    async fn list_libraries(&self) -> Result<LibraryPage, MediaServerError> {
        let session = self.require_session()?;
        let (path, query) = self.backend.libraries_request(&session.user_id)?;
        let value = self
            .request_json(Method::GET, &path, query, None, AuthMode::WithSession)
            .await?;
        parse_libraries(&value)
    }

    async fn list_items(&self, query: &ItemQuery) -> Result<ItemPage, MediaServerError> {
        let session = self.require_session()?;
        let (path, mut pairs) = self.backend.items_request(&session.user_id)?;
        pairs.extend(item_query_pairs(self.backend, query));
        let value = self
            .request_json(Method::GET, &path, pairs, None, AuthMode::WithSession)
            .await?;
        parse_page(&value)
    }

    async fn list_all_items(&self, query: &ItemQuery) -> Result<AllItemsPage, MediaServerError> {
        const PAGE_SIZE: u32 = 500;
        const MAX_PAGES: u32 = 100_000;
        let mut start = query.start_index;
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut skipped = 0u32;
        let mut total: Option<u32> = None;
        let mut total_changed = false;
        let mut pages = 0u32;
        loop {
            if pages >= MAX_PAGES {
                break;
            }
            pages = pages.saturating_add(1);
            let mut page_query = query.clone();
            page_query.start_index = start;
            page_query.limit = Some(PAGE_SIZE);
            let page = self.list_items(&page_query).await?;
            if let Some(reported) = page.total {
                match total {
                    Some(previous) if previous != reported => total_changed = true,
                    _ => {}
                }
                total = Some(reported);
            }
            if page.items.is_empty() {
                break;
            }
            let raw_count = page.items.len().saturating_add(page.skipped as usize);
            let mut new_unique = 0usize;
            for item in page.items {
                if seen.insert(item.id.clone()) {
                    new_unique = new_unique.saturating_add(1);
                    items.push(item);
                }
            }
            skipped = skipped.saturating_add(page.skipped);
            if raw_count == 0 || new_unique == 0 {
                break;
            }
            let raw_u32 = u32::try_from(raw_count).unwrap_or(u32::MAX);
            let next = start.saturating_add(raw_u32);
            if next <= start {
                break;
            }
            start = next;
        }
        let expected = total.map(|reported| reported.saturating_sub(query.start_index));
        let complete =
            !total_changed && expected.is_some_and(|expected| items.len() as u32 == expected);
        Ok(AllItemsPage {
            items,
            complete,
            total,
            skipped,
        })
    }

    async fn get_item(&self, item_id: &str) -> Result<MediaItem, MediaServerError> {
        let session = self.require_session()?;
        let (path, mut query) = self
            .backend
            .item_detail_request(&session.user_id, item_id)?;
        query.push((
            "fields".to_string(),
            "Chapters,MediaSources,MediaStreams".to_string(),
        ));
        let value = self
            .request_json(Method::GET, &path, query, None, AuthMode::WithSession)
            .await?;
        parse_item(&value).ok_or(MediaServerError::InvalidResponse)
    }

    async fn list_seasons(&self, series_id: &str) -> Result<ItemPage, MediaServerError> {
        let session = self.require_session()?;
        let (path, mut query) = self.backend.seasons_request(&session.user_id, series_id)?;
        query.push(("fields".to_string(), LIST_FIELDS.to_string()));
        query.push(("enableUserData".to_string(), "true".to_string()));
        let value = self
            .request_json(Method::GET, &path, query, None, AuthMode::WithSession)
            .await?;
        parse_page(&value)
    }

    async fn list_episodes(
        &self,
        series_id: &str,
        season_id: Option<&str>,
    ) -> Result<ItemPage, MediaServerError> {
        let session = self.require_session()?;
        let (path, mut query) = self.backend.episodes_request(&session.user_id, series_id)?;
        if let Some(season_id) = season_id {
            query.push(("seasonId".to_string(), season_id.to_string()));
        }
        query.push(("fields".to_string(), LIST_FIELDS.to_string()));
        query.push(("enableUserData".to_string(), "true".to_string()));
        let value = self
            .request_json(Method::GET, &path, query, None, AuthMode::WithSession)
            .await?;
        parse_page(&value)
    }

    async fn list_resume(
        &self,
        start_index: u32,
        limit: u32,
    ) -> Result<ItemPage, MediaServerError> {
        let session = self.require_session()?;
        let (path, mut query) = self.backend.resume_request(&session.user_id)?;
        if start_index > 0 {
            query.push(("startIndex".to_string(), start_index.to_string()));
        }
        if limit > 0 {
            query.push(("limit".to_string(), limit.to_string()));
        }
        query.push(("fields".to_string(), LIST_FIELDS.to_string()));
        query.push(("enableUserData".to_string(), "true".to_string()));
        let value = self
            .request_json(Method::GET, &path, query, None, AuthMode::WithSession)
            .await?;
        parse_page(&value)
    }

    async fn list_next_up(
        &self,
        series_id: Option<&str>,
        start_index: u32,
        limit: u32,
    ) -> Result<ItemPage, MediaServerError> {
        let session = self.require_session()?;
        let (path, mut query) = self.backend.next_up_request(&session.user_id);
        if start_index > 0 {
            query.push(("startIndex".to_string(), start_index.to_string()));
        }
        if limit > 0 {
            query.push(("limit".to_string(), limit.to_string()));
        }
        if let Some(series_id) = series_id {
            query.push(("seriesId".to_string(), series_id.to_string()));
        }
        query.push(("fields".to_string(), LIST_FIELDS.to_string()));
        query.push(("enableUserData".to_string(), "true".to_string()));
        let value = self
            .request_json(Method::GET, &path, query, None, AuthMode::WithSession)
            .await?;
        parse_page(&value)
    }

    async fn next_episode(
        &self,
        series_id: &str,
        after_item_id: Option<&str>,
    ) -> Result<Option<MediaItem>, MediaServerError> {
        let page = self.list_episodes(series_id, None).await?;
        let is_special = |item: &MediaItem| item.parent_index_number == Some(0);
        if let Some(after_item_id) = after_item_id {
            let Some(position) = page.items.iter().position(|item| item.id == after_item_id) else {
                return Ok(None);
            };
            let include_specials = page.items.get(position).is_some_and(is_special);
            return Ok(page
                .items
                .iter()
                .skip(position.saturating_add(1))
                .find(|item| include_specials || !is_special(item))
                .cloned());
        }
        Ok(page
            .items
            .iter()
            .find(|item| !item.user_data.played && !is_special(item))
            .cloned()
            .or_else(|| page.items.iter().find(|item| !is_special(item)).cloned()))
    }

    async fn list_latest(
        &self,
        parent_id: Option<&str>,
        limit: u32,
    ) -> Result<ItemPage, MediaServerError> {
        let session = self.require_session()?;
        let (path, mut query) = self.backend.latest_request(&session.user_id)?;
        if let Some(parent_id) = parent_id {
            query.push(("parentId".to_string(), parent_id.to_string()));
        }
        if limit > 0 {
            query.push(("limit".to_string(), limit.to_string()));
        }
        query.push(("fields".to_string(), LIST_FIELDS.to_string()));
        query.push(("enableUserData".to_string(), "true".to_string()));
        let value = self
            .request_json(Method::GET, &path, query, None, AuthMode::WithSession)
            .await?;
        parse_bare_items(&value)
    }

    fn image_request(
        &self,
        item_id: &str,
        image_type: ImageType,
        index: Option<u32>,
        max_width: Option<u32>,
        tag: Option<&str>,
    ) -> Result<RequestSpec, MediaServerError> {
        let session = self.require_session()?;
        let path = self
            .backend
            .image_path(item_id, image_type.as_str(), index)?;
        let mut query = Vec::new();
        if let Some(width) = max_width {
            query.push(("maxWidth".to_string(), width.to_string()));
        }
        if let Some(tag) = tag.filter(|value| !value.is_empty()) {
            query.push(("tag".to_string(), tag.to_string()));
        }
        let query = self.backend.finalize_query(query);
        let url = endpoint_url(&self.base_url, &path, &query)?;
        Ok(RequestSpec {
            url: url.to_string(),
            headers: self
                .backend
                .auth_headers(&self.options, Some(&session), true),
        })
    }

    fn stream_request(
        &self,
        item_id: &str,
        media_source_id: &str,
    ) -> Result<RequestSpec, MediaServerError> {
        let session = self.require_session()?;
        let path = self.backend.stream_path(item_id, false)?;
        let query = self.backend.finalize_query(vec![
            ("static".to_string(), "true".to_string()),
            ("mediaSourceId".to_string(), media_source_id.to_string()),
            ("deviceId".to_string(), self.options.device_id.clone()),
        ]);
        Ok(RequestSpec {
            url: endpoint_url(&self.base_url, &path, &query)?.to_string(),
            headers: self
                .backend
                .auth_headers(&self.options, Some(&session), true),
        })
    }

    fn subtitle_request(
        &self,
        item_id: &str,
        media_source_id: &str,
        stream_index: i32,
        format: &str,
    ) -> Result<RequestSpec, MediaServerError> {
        let session = self.require_session()?;
        let path =
            self.backend
                .subtitle_fallback_path(item_id, media_source_id, stream_index, format)?;
        Ok(RequestSpec {
            url: join_base_path(&self.base_url, &path)?.to_string(),
            headers: self
                .backend
                .auth_headers(&self.options, Some(&session), true),
        })
    }

    async fn playback_plan(
        &self,
        request: PlaybackRequest,
    ) -> Result<PlaybackPlan, MediaServerError> {
        let session = self.require_session()?.clone();
        let item = self.get_item(&request.item_id).await?;
        let direct = matches!(request.mode, PlaybackMode::Direct);
        let transcode_options = match &request.mode {
            PlaybackMode::Direct => None,
            PlaybackMode::Transcode(options) => Some(options),
        };
        let transcode_needs_source = transcode_options.is_some_and(|options| {
            options.audio_stream_index.is_some() || options.subtitle_stream_index.is_some()
        });
        let effective_media_source_id = match &request.media_source_id {
            Some(media_source_id) => Some(media_source_id.clone()),
            None if transcode_needs_source => {
                item.versions.first().map(|version| version.id.clone())
            }
            None => None,
        };
        let profile = match transcode_options {
            Some(options) => Self::transcode_device_profile(options),
            None => Self::direct_device_profile(),
        };
        let mut body = serde_json::Map::new();
        body.insert("UserId".to_string(), json!(session.user_id));
        body.insert("DeviceProfile".to_string(), profile);
        body.insert("EnableDirectPlay".to_string(), json!(direct));
        body.insert("EnableDirectStream".to_string(), json!(direct));
        body.insert("EnableTranscoding".to_string(), json!(!direct));
        body.insert("AllowVideoStreamCopy".to_string(), json!(false));
        body.insert("AllowAudioStreamCopy".to_string(), json!(false));
        if direct {
            body.insert("MaxStreamingBitrate".to_string(), json!(120_000_000));
        }
        if let Some(media_source_id) = &effective_media_source_id {
            body.insert("MediaSourceId".to_string(), json!(media_source_id));
        }
        if let Some(options) = transcode_options {
            if let Some(bitrate) = options.max_bitrate_bps {
                body.insert("MaxStreamingBitrate".to_string(), json!(bitrate));
            }
            if let Some(index) = options.audio_stream_index {
                body.insert("AudioStreamIndex".to_string(), json!(index));
            }
            if let Some(index) = options.subtitle_stream_index {
                body.insert("SubtitleStreamIndex".to_string(), json!(index));
            }
        }
        let body_value = Value::Object(body);
        let (playback_path, playback_query) = self
            .backend
            .playback_info_request(&session.user_id, &request.item_id)?;
        let playback_value = self
            .request_json(
                Method::POST,
                &playback_path,
                playback_query,
                Some(&body_value),
                AuthMode::WithSession,
            )
            .await?;
        let parsed = parse_playback_info(&playback_value, &request.item_id, self.backend)?;
        if parsed.sources.is_empty() {
            return Err(if parsed.error_code.is_some() {
                MediaServerError::Unsupported
            } else {
                MediaServerError::InvalidResponse
            });
        }
        let selected_index = if let Some(wanted) = &effective_media_source_id {
            parsed
                .sources
                .iter()
                .position(|source| source.version.id == *wanted)
                .ok_or(MediaServerError::NotFound)?
        } else if direct {
            parsed
                .sources
                .iter()
                .position(|source| source.supports_direct_play || source.supports_direct_stream)
                .unwrap_or_default()
        } else {
            parsed
                .sources
                .iter()
                .position(|source| source.supports_transcoding && source.transcoding_url.is_some())
                .unwrap_or_default()
        };
        let play_session_id = match parsed
            .play_session_id
            .clone()
            .filter(|value| !value.is_empty())
        {
            Some(value) => value,
            None => uuid::Uuid::new_v4().to_string(),
        };
        let (intro, outro) = self.fetch_segments(&request.item_id).await;
        let selected = &parsed.sources[selected_index];
        let selected_version_id = if selected.version.id.is_empty() {
            request.item_id.clone()
        } else {
            selected.version.id.clone()
        };
        let versions: Vec<MediaVersion> = if item.versions.is_empty() {
            parsed
                .sources
                .iter()
                .map(|source| source.version.clone())
                .collect()
        } else {
            item.versions.clone()
        };
        let tracks: Vec<MediaTrack> = versions
            .iter()
            .flat_map(|version| version.tracks.iter().cloned())
            .collect();
        let headers = self
            .backend
            .auth_headers(&self.options, Some(&session), true);
        let (delivery, request_spec, container) = if direct {
            let has_video = selected
                .version
                .tracks
                .iter()
                .any(|track| track.kind == TrackKind::Video);
            let has_audio = selected
                .version
                .tracks
                .iter()
                .any(|track| track.kind == TrackKind::Audio);
            let audio_only = item.kind == MediaKind::Audio || (!has_video && has_audio);
            let stream_path = self.backend.stream_path(&request.item_id, audio_only)?;
            let stream_query = self.backend.finalize_query(vec![
                ("static".to_string(), "true".to_string()),
                ("mediaSourceId".to_string(), selected_version_id.clone()),
                ("playSessionId".to_string(), play_session_id.clone()),
                ("deviceId".to_string(), self.options.device_id.clone()),
            ]);
            let url = endpoint_url(&self.base_url, &stream_path, &stream_query)?;
            (
                PlaybackDelivery::Direct,
                RequestSpec {
                    url: url.to_string(),
                    headers: headers.clone(),
                },
                selected
                    .container
                    .clone()
                    .or_else(|| item.container.clone()),
            )
        } else {
            let raw_url = selected
                .transcoding_url
                .as_ref()
                .ok_or(MediaServerError::Unsupported)?;
            let resolved = resolve_server_url(&self.base_url, raw_url)?;
            let (url, request_headers) = if resolved.same_origin {
                let mut url = resolved.url;
                strip_token_query(&mut url);
                (url.to_string(), headers.clone())
            } else {
                let url = match resolved.raw_absolute {
                    Some(raw) => raw,
                    None => resolved.url.to_string(),
                };
                (url, Vec::new())
            };
            (
                PlaybackDelivery::Hls,
                RequestSpec {
                    url,
                    headers: request_headers,
                },
                selected
                    .transcoding_container
                    .clone()
                    .or_else(|| Some("ts".to_string())),
            )
        };
        let (external_subtitles, unavailable_subtitles) =
            self.external_subtitles(&session, &request.item_id, &selected.version)?;
        let chapters = if !item.chapters.is_empty() {
            item.chapters.clone()
        } else {
            selected.chapters.clone()
        };
        let (audio_stream_index, subtitle_stream_index) = match transcode_options {
            Some(options) => (
                options
                    .audio_stream_index
                    .or(selected.default_audio_stream_index),
                options
                    .subtitle_stream_index
                    .or(selected.default_subtitle_stream_index),
            ),
            None => (
                selected.default_audio_stream_index,
                selected.default_subtitle_stream_index,
            ),
        };
        Ok(PlaybackPlan {
            request: request_spec,
            delivery,
            file_size_bytes: selected.raw_size.or(selected.version.size_bytes),
            container,
            play_session_id,
            media_source_id: selected_version_id,
            versions,
            tracks,
            external_subtitles,
            unavailable_subtitles,
            chapters,
            intro,
            outro,
            audio_stream_index,
            subtitle_stream_index,
        })
    }

    async fn report_playback_start(&self, report: &PlaybackReport) -> Result<(), MediaServerError> {
        self.send_report(
            self.backend.playback_start_path(),
            report,
            ReportKind::Start,
        )
        .await
    }

    async fn report_playback_progress(
        &self,
        report: &PlaybackReport,
    ) -> Result<(), MediaServerError> {
        self.send_report(
            self.backend.playback_progress_path(),
            report,
            ReportKind::Progress,
        )
        .await
    }

    async fn report_playback_stopped(
        &self,
        report: &PlaybackReport,
    ) -> Result<(), MediaServerError> {
        self.send_report(
            self.backend.playback_stopped_path(),
            report,
            ReportKind::Stopped,
        )
        .await
    }

    async fn set_played(
        &self,
        item_id: &str,
        played: bool,
        played_at_epoch_sec: Option<i64>,
    ) -> Result<(), MediaServerError> {
        let session = self.require_session()?;
        let (path, mut query) = self.backend.played_request(&session.user_id, item_id)?;
        if let Some(at) = played_at_epoch_sec.filter(|_| played) {
            let iso = date_time(at);
            query.push(match self.backend {
                Backend::Jellyfin => ("datePlayed".to_string(), iso),
                // Emby takes the digits of the UTC time alone.
                Backend::Emby => (
                    "DatePlayed".to_string(),
                    iso.chars().filter(char::is_ascii_digit).collect(),
                ),
            });
        }
        let method = if played { Method::POST } else { Method::DELETE };
        self.request_empty(method, &path, query, None, AuthMode::WithSession)
            .await
    }

    async fn set_user_data(
        &self,
        item_id: &str,
        position_ms: u64,
        played: bool,
        last_played_at_epoch_sec: Option<i64>,
    ) -> Result<(), MediaServerError> {
        let session = self.require_session()?;
        let mut body = serde_json::Map::new();
        let (path, query) = match self.backend {
            // Jellyfin changes the fields it is sent and keeps the others.
            Backend::Jellyfin => (
                format!("/UserItems/{}/UserData", encode_path_segment(item_id)?),
                vec![("userId".to_string(), session.user_id.clone())],
            ),
            // Emby does not say it does, so the whole record is sent back.
            Backend::Emby => {
                let (path, query) = self
                    .backend
                    .item_detail_request(&session.user_id, item_id)?;
                let item = self
                    .request_json(Method::GET, &path, query, None, AuthMode::WithSession)
                    .await?;
                if let Some(data) = item.get("UserData").and_then(Value::as_object) {
                    body.clone_from(data);
                }
                (
                    format!(
                        "/Users/{}/Items/{}/UserData",
                        encode_path_segment(&session.user_id)?,
                        encode_path_segment(item_id)?
                    ),
                    Vec::new(),
                )
            }
        };
        body.insert(
            "PlaybackPositionTicks".to_string(),
            json!(ms_to_ticks(position_ms)),
        );
        body.insert("Played".to_string(), json!(played));
        if let Some(at) = last_played_at_epoch_sec {
            body.insert("LastPlayedDate".to_string(), json!(date_time(at)));
        }
        self.request_empty(
            Method::POST,
            &path,
            query,
            Some(&Value::Object(body)),
            AuthMode::WithSession,
        )
        .await
    }

    async fn stop_transcode_session(&self, play_session_id: &str) -> Result<(), MediaServerError> {
        let _session = self.require_session()?;
        let query = vec![
            ("deviceId".to_string(), self.options.device_id.clone()),
            ("playSessionId".to_string(), play_session_id.to_string()),
        ];
        self.request_empty(
            Method::DELETE,
            self.backend.stop_transcode_path(),
            query,
            None,
            AuthMode::WithSession,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::url_util::AddressPlan;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    const PUBLIC_JSON: &str = r#"{"ProductName":"Jellyfin Server","ServerName":"Unit","Version":"12.4.0","Id":"srv-unit"}"#;

    async fn spawn_plain() -> (Url, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buffer = [0u8; 2048];
                    let _ = stream.read(&mut buffer).await;
                    let body = PUBLIC_JSON.as_bytes();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (
            Url::parse(&format!("http://127.0.0.1:{}/", addr.port())).expect("url"),
            handle,
        )
    }

    #[allow(deprecated)]
    async fn spawn_tls() -> (Url, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind tls");
        let addr = listener.local_addr().expect("addr tls");
        let cert_bytes: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/self_signed_cert.der"
        ));
        let key_bytes: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/self_signed_key.der"
        ));
        let cert = rustls::pki_types::CertificateDer::from(cert_bytes.to_vec());
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(key_bytes.to_vec()),
        );
        let config = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .expect("tls config");
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if let Ok(mut tls) = acceptor.accept(stream).await {
                        let mut buffer = [0u8; 2048];
                        let _ = tls.read(&mut buffer).await;
                        let body = PUBLIC_JSON.as_bytes();
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = tls.write_all(head.as_bytes()).await;
                        let _ = tls.write_all(body).await;
                        let _ = tls.shutdown().await;
                    }
                });
            }
        });
        (
            Url::parse(&format!("https://127.0.0.1:{}/", addr.port())).expect("url"),
            handle,
        )
    }

    fn test_options() -> ClientOptions {
        ClientOptions {
            device_id: "unit-device".to_string(),
            connect_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(3),
            ..Default::default()
        }
    }

    fn plan_for(candidates: Vec<Url>, is_local: bool, input_scheme: Option<&str>) -> AddressPlan {
        let original_host = candidates
            .first()
            .and_then(|url| url.host_str())
            .unwrap_or("127.0.0.1")
            .to_string();
        AddressPlan {
            candidates,
            original_host,
            original_port: None,
            is_local,
            input_scheme: input_scheme.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn probe_public_http_only_returns_plaintext_only() {
        let (plain, handle) = spawn_plain().await;
        let plan = plan_for(vec![plain], false, None);
        let error = probe_plan(&plan, &test_options()).await.err();
        assert_eq!(error, Some(MediaServerError::PlaintextOnly));
        handle.abort();

        let (plain, handle) = spawn_plain().await;
        let plan = plan_for(vec![plain], false, Some("http"));
        let outcome = probe_plan(&plan, &test_options())
            .await
            .expect("explicit http");
        assert!(!outcome.info.encrypted);
        handle.abort();
    }

    #[tokio::test]
    async fn probe_local_falls_back_to_http_after_certificate_error() {
        let (tls, tls_handle) = spawn_tls().await;
        let (plain, plain_handle) = spawn_plain().await;
        let plan = plan_for(vec![tls, plain], true, None);
        let outcome = probe_plan(&plan, &test_options())
            .await
            .expect("local fallback");
        assert!(!outcome.info.encrypted);
        assert!(outcome.info.base_url.starts_with("http://"));
        tls_handle.abort();
        plain_handle.abort();
    }

    #[tokio::test]
    async fn probe_reports_certificate_only_when_all_candidates_fail() {
        let (tls, tls_handle) = spawn_tls().await;
        let plan = plan_for(vec![tls.clone()], false, None);
        let error = probe_plan(&plan, &test_options()).await.err();
        assert_eq!(error, Some(MediaServerError::UntrustedCertificate));
        tls_handle.abort();

        let (tls, tls_handle) = spawn_tls().await;
        let (plain, plain_handle) = spawn_plain().await;
        let plan = plan_for(vec![tls, plain], false, None);
        let error = probe_plan(&plan, &test_options()).await.err();
        assert_eq!(error, Some(MediaServerError::PlaintextOnly));
        tls_handle.abort();
        plain_handle.abort();
    }

    #[tokio::test]
    async fn probe_accepts_pinned_self_signed_certificate_and_rejects_mismatch() {
        let cert_bytes: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/self_signed_cert.der"
        ));
        let cert = rustls::pki_types::CertificateDer::from(cert_bytes.to_vec());
        let expected_sha256 = velox_protocol::tls::cert_info(&cert)
            .expect("fixture cert info")
            .sha256;

        let (tls, tls_handle) = spawn_tls().await;
        let plan = plan_for(vec![tls.clone()], false, Some("https"));

        let pinned_ok = test_options().with_pinned_cert_sha256(expected_sha256.clone());
        let outcome = probe_plan(&plan, &pinned_ok)
            .await
            .expect("pinned certificate accepted");
        assert!(outcome.info.encrypted);

        let wrong_pin = "0".repeat(64);
        let pinned_wrong = test_options().with_pinned_cert_sha256(wrong_pin.clone());
        let error = probe_plan(&plan, &pinned_wrong).await.err();
        match error {
            Some(MediaServerError::CertificateChanged {
                expected,
                presented,
            }) => {
                assert_eq!(expected, wrong_pin);
                assert_eq!(presented.sha256, expected_sha256);
            }
            other => panic!("expected CertificateChanged, got {other:?}"),
        }

        let malformed = test_options().with_pinned_cert_sha256("not-a-sha256");
        assert_eq!(
            probe_plan(&plan, &malformed).await.err(),
            Some(MediaServerError::InvalidAddress)
        );
        tls_handle.abort();
    }
}
