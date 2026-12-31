use crate::error::{CertificateInfo, ProtocolError};
use crate::source::{BoxFuture, MediaSource};
use base64::Engine;
use bytes::Bytes;
use md5::Md5;
use reqwest::header::{
    HeaderName, HeaderValue, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_LENGTH, CONTENT_RANGE, ETAG,
    LAST_MODIFIED, LOCATION, WWW_AUTHENTICATE,
};
use reqwest::{Method, RequestBuilder, StatusCode};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::timeout;
use url::{Host, Url};
use x509_parser::parse_x509_certificate;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_MAX_REDIRECTS: usize = 5;

/// HTTP methods supported by the HTTP client.
#[derive(Clone)]
pub enum Auth {
    /// No authentication.
    None,
    /// HTTP Basic authentication.
    Basic {
        /// User name.
        username: String,
        /// Secret value (never shown in Debug output).
        password: String,
    },
    /// HTTP Digest authentication (MD5 and SHA-256, qop=auth).
    Digest {
        /// User name.
        username: String,
        /// Secret value (never shown in Debug output).
        password: String,
    },
    /// Bearer token authentication.
    Bearer {
        /// Token value.
        token: String,
    },
    /// Extra custom request headers (treated as credentials on redirects).
    Headers(Vec<(String, String)>),
}

impl Auth {
    /// No authentication.
    pub fn none() -> Self {
        Self::None
    }
    /// HTTP Basic authentication.
    pub fn basic(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self::Basic {
            username: username.into(),
            password: password.into(),
        }
    }
    /// HTTP Digest authentication.
    pub fn digest(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self::Digest {
            username: username.into(),
            password: password.into(),
        }
    }
    /// Bearer token authentication.
    pub fn bearer(token: impl Into<String>) -> Self {
        Self::Bearer {
            token: token.into(),
        }
    }
    /// Custom request headers.
    pub fn headers(headers: Vec<(String, String)>) -> Self {
        Self::Headers(headers)
    }
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::None => f.write_str("None"),
            Auth::Basic { username, .. } => f
                .debug_struct("Basic")
                .field("username", username)
                .field("password", &"<redacted>")
                .finish(),
            Auth::Digest { username, .. } => f
                .debug_struct("Digest")
                .field("username", username)
                .field("password", &"<redacted>")
                .finish(),
            Auth::Bearer { .. } => f
                .debug_struct("Bearer")
                .field("token", &"<redacted>")
                .finish(),
            Auth::Headers(headers) => f
                .debug_tuple("Headers")
                .field(&format_args!("{} header(s) <redacted>", headers.len()))
                .finish(),
        }
    }
}

/// HTTP client configuration.
#[derive(Debug, Clone)]
pub struct HttpConfig {
    /// HTTP method.
    pub auth: Auth,
    /// Optional lowercase/colon-separated SHA-256 fingerprint of a single
    /// explicitly trusted server certificate.
    pub pinned_cert_sha256: Option<String>,
    /// Timeout applied to each request/response chunk.
    pub timeout: Duration,
    /// Maximum number of redirects followed for one request.
    pub max_redirects: usize,
    /// Additional DER root certificates trusted by the normal verifier.
    pub extra_root_certificates: Vec<Vec<u8>>,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            auth: Auth::None,
            pinned_cert_sha256: None,
            timeout: DEFAULT_TIMEOUT,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            extra_root_certificates: Vec::new(),
        }
    }
}

impl HttpConfig {
    /// Sets the authentication method.
    pub fn with_auth(mut self, auth: Auth) -> Self {
        self.auth = auth;
        self
    }
    /// Pins one certificate by SHA-256 fingerprint.
    pub fn with_pinned_cert_sha256(mut self, fingerprint: impl Into<String>) -> Self {
        self.pinned_cert_sha256 = Some(fingerprint.into());
        self
    }
    /// Sets the per-request timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
    /// Adds a DER-encoded root certificate trusted by normal TLS validation.
    pub fn with_root_certificate(mut self, der: impl Into<Vec<u8>>) -> Self {
        self.extra_root_certificates.push(der.into());
        self
    }
}

#[derive(Debug, Clone)]
struct DigestChallenge {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    algorithm: DigestAlgorithm,
    qop_auth: bool,
    stale: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DigestAlgorithm {
    Md5,
    Md5Sess,
    Sha256,
    Sha256Sess,
}

impl DigestAlgorithm {
    fn name(self) -> &'static str {
        match self {
            DigestAlgorithm::Md5 => "MD5",
            DigestAlgorithm::Md5Sess => "MD5-sess",
            DigestAlgorithm::Sha256 => "SHA-256",
            DigestAlgorithm::Sha256Sess => "SHA-256-sess",
        }
    }
    fn hash(self, bytes: &[u8]) -> String {
        match self {
            DigestAlgorithm::Md5 | DigestAlgorithm::Md5Sess => {
                let digest = Md5::digest(bytes);
                hex_bytes(&digest)
            }
            DigestAlgorithm::Sha256 | DigestAlgorithm::Sha256Sess => {
                let digest = Sha256::digest(bytes);
                hex_bytes(&digest)
            }
        }
    }
    fn is_sess(self) -> bool {
        matches!(self, DigestAlgorithm::Md5Sess | DigestAlgorithm::Sha256Sess)
    }
}

#[derive(Default)]
struct DigestState {
    challenge: Option<DigestChallenge>,
    counts: HashMap<String, u32>,
}

fn store_digest_challenge(state: &mut DigestState, challenge: DigestChallenge) {
    let nonce = challenge.nonce.clone();
    state.counts.retain(|key, _| key == &nonce);
    state.challenge = Some(challenge);
}

/// Result of a low-level probe request, including redirect target and
/// authentication challenges.
#[derive(Debug, Clone)]
pub struct HttpProbe {
    /// URL after following same/other redirects.
    pub final_url: Url,
    /// HTTP response status code.
    pub status: u16,
    /// All `WWW-Authenticate` header values returned by the server.
    pub www_authenticate: Vec<String>,
}

/// Result of a request after redirects and authentication.
pub(crate) struct HttpResponse {
    pub(crate) final_url: Url,
    pub(crate) response: reqwest::Response,
    timeout: Duration,
}

impl HttpResponse {
    pub(crate) fn status(&self) -> StatusCode {
        self.response.status()
    }

    pub(crate) fn headers(&self) -> &reqwest::header::HeaderMap {
        self.response.headers()
    }

    pub(crate) async fn chunk(&mut self) -> Result<Option<Bytes>, ProtocolError> {
        match timeout(self.timeout, self.response.chunk()).await {
            Err(_) => Err(ProtocolError::Timeout(self.timeout)),
            Ok(Err(err)) => {
                if err.is_timeout() {
                    Err(ProtocolError::Timeout(self.timeout))
                } else {
                    Err(ProtocolError::Interrupted(
                        "connection interrupted while reading response".to_string(),
                    ))
                }
            }
            Ok(Ok(chunk)) => Ok(chunk),
        }
    }

    pub(crate) async fn read_body_limited(&mut self, limit: u64) -> Result<Bytes, ProtocolError> {
        let mut out = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            if out.len() as u64 + chunk.len() as u64 > limit {
                return Err(ProtocolError::TooLarge(format!(
                    "response exceeds {limit} bytes"
                )));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(Bytes::from(out))
    }
}

fn cert_info(cert: &CertificateDer<'_>) -> Option<CertificateInfo> {
    let (_, parsed) = parse_x509_certificate(cert.as_ref()).ok()?;
    let validity = parsed.validity();
    Some(CertificateInfo {
        sha256: hex_bytes(&Sha256::digest(cert.as_ref())),
        subject: parsed.subject().to_string(),
        not_before: validity.not_before.to_string(),
        not_after: validity.not_after.to_string(),
    })
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn parse_fingerprint(input: &str) -> Result<[u8; 32], ProtocolError> {
    let cleaned: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .collect();
    if cleaned.len() != 64 {
        return Err(ProtocolError::InvalidUrl(
            "pinned certificate fingerprint must be 64 hex characters".to_string(),
        ));
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&cleaned[i * 2..i * 2 + 2], 16).map_err(|_| {
            ProtocolError::InvalidUrl("invalid pinned certificate fingerprint".to_string())
        })?;
    }
    Ok(out)
}

struct FailureRecorder {
    system: Mutex<Option<(String, CertificateInfo)>>,
    pinned: Mutex<Option<(String, CertificateInfo)>>,
}

impl fmt::Debug for FailureRecorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FailureRecorder")
    }
}

fn normalize_host_key(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

fn url_host_key(url: &Url) -> String {
    match url.host() {
        Some(Host::Ipv6(ip)) => ip.to_string(),
        Some(Host::Ipv4(ip)) => ip.to_string(),
        Some(Host::Domain(domain)) => domain.to_ascii_lowercase(),
        None => String::new(),
    }
}

impl FailureRecorder {
    fn take(&self, host: &str) -> Option<CertificateInfo> {
        let host = normalize_host_key(host);
        for slot in [&self.system, &self.pinned] {
            let mut guard = crate::lock(slot);
            if guard.as_ref().is_some_and(|(key, _)| key == &host) {
                return guard.take().map(|(_, info)| info);
            }
        }
        None
    }
}

fn failure_info(cert: &CertificateDer<'_>) -> CertificateInfo {
    cert_info(cert).unwrap_or_else(|| CertificateInfo {
        sha256: hex_bytes(&Sha256::digest(cert.as_ref())),
        subject: "<unparseable>".to_string(),
        not_before: String::new(),
        not_after: String::new(),
    })
}

#[allow(deprecated)]
fn verifier_with_recorder(
    pinned: Option<[u8; 32]>,
    recorder: Arc<FailureRecorder>,
    extra_roots: &[Vec<u8>],
) -> Result<rustls::ClientConfig, ProtocolError> {
    let provider: Arc<CryptoProvider> = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for der in extra_roots {
        roots
            .add(CertificateDer::from(der.clone()))
            .map_err(|err| {
                ProtocolError::InvalidResponse(format!("invalid root certificate: {err}"))
            })?;
    }
    let inner = rustls::client::WebPkiServerVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::clone(&provider),
    )
    .build()
    .map_err(|err| ProtocolError::InvalidResponse(format!("TLS verifier init failed: {err}")))?;
    let verifier: Arc<dyn ServerCertVerifier> = match pinned {
        Some(pin) => Arc::new(SharedPinnedVerifier {
            pin,
            inner,
            provider: Arc::clone(&provider),
            recorder,
        }),
        None => Arc::new(SharedSystemVerifier {
            inner,
            provider: Arc::clone(&provider),
            recorder,
        }),
    };
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
        .map_err(|err| ProtocolError::InvalidResponse(format!("TLS setup failed: {err}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(config)
}

struct SharedSystemVerifier {
    inner: Arc<rustls::client::WebPkiServerVerifier>,
    provider: Arc<CryptoProvider>,
    recorder: Arc<FailureRecorder>,
}

impl fmt::Debug for SharedSystemVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedSystemVerifier")
    }
}

impl ServerCertVerifier for SharedSystemVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(verified) => Ok(verified),
            Err(err) => {
                *crate::lock(&self.recorder.system) = Some((
                    normalize_host_key(&server_name.to_str()),
                    failure_info(end_entity),
                ));
                Err(err)
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

struct SharedPinnedVerifier {
    pin: [u8; 32],
    inner: Arc<rustls::client::WebPkiServerVerifier>,
    provider: Arc<CryptoProvider>,
    recorder: Arc<FailureRecorder>,
}

impl fmt::Debug for SharedPinnedVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedPinnedVerifier")
    }
}

impl ServerCertVerifier for SharedPinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let actual: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if actual == self.pin {
            return Ok(ServerCertVerified::assertion());
        }
        *crate::lock(&self.recorder.pinned) = Some((
            normalize_host_key(&server_name.to_str()),
            failure_info(end_entity),
        ));
        Err(TlsError::InvalidCertificate(
            rustls::CertificateError::ApplicationVerificationFailure,
        ))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

fn is_local_host(host: Option<Host<&str>>) -> bool {
    match host {
        Some(Host::Ipv4(ip)) => {
            let o = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        Some(Host::Ipv6(ip)) => {
            let mapped = ip.to_ipv4_mapped();
            if let Some(v4) = mapped {
                return is_local_host(Some(Host::Ipv4(v4)));
            }
            let seg = ip.segments();
            ip.is_loopback()
                || ip.is_unspecified()
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
        }
        Some(Host::Domain(domain)) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            !lower.contains('.')
                || lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".lan")
                || lower.ends_with(".home.arpa")
        }
        None => true,
    }
}

fn origin_from_url(url: &Url) -> Option<Origin> {
    let port = url.port_or_known_default()?;
    Some(Origin {
        scheme: url.scheme().to_string(),
        host: url_host_key(url),
        port,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

fn exact_origin_match(origin: &Origin, url: &Url) -> bool {
    url.scheme() == origin.scheme
        && url_host_key(url) == origin.host
        && url.port_or_known_default() == Some(origin.port)
}

fn credentials_allowed(origin: &Origin, url: &Url) -> bool {
    if exact_origin_match(origin, url) {
        return true;
    }
    // Same host moving from http default port to https default port keeps
    // credentials; every other cross-origin request drops them.
    origin.scheme == "http"
        && origin.port == 80
        && url.scheme() == "https"
        && url_host_key(url) == origin.host
        && url.port_or_known_default() == Some(443)
}

fn header_value(bytes: impl AsRef<[u8]>, what: &str) -> Result<HeaderValue, ProtocolError> {
    HeaderValue::from_bytes(bytes.as_ref())
        .map_err(|_| ProtocolError::InvalidResponse(format!("invalid {what} header value")))
}

fn header_name(name: &str) -> Result<HeaderName, ProtocolError> {
    HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| ProtocolError::InvalidResponse("invalid request header name".to_string()))
}

fn is_slash_only_downgrade(current: &Url, next: &Url) -> bool {
    if current.scheme() != "https" || next.scheme() != "http" {
        return false;
    }
    if current.host() != next.host() {
        return false;
    }
    let same_port = current.port_or_known_default() == next.port_or_known_default()
        || (current.port().is_none() && next.port().is_none());
    if !same_port {
        return false;
    }
    let expected_path = format!("{}/", current.path());
    next.path() == expected_path && next.query() == current.query()
}

fn build_reqwest_client(
    tls: rustls::ClientConfig,
    timeout: Duration,
    no_proxy: bool,
) -> Result<reqwest::Client, ProtocolError> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .use_preconfigured_tls(tls)
        .connect_timeout(timeout);
    if no_proxy {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|err| ProtocolError::InvalidResponse(format!("HTTP client init failed: {err}")))
}

/// HTTP client shared by HTTP-backed backends.
pub struct HttpClient {
    config: HttpConfig,
    origin: Option<Origin>,
    normal_proxied: reqwest::Client,
    normal_direct: reqwest::Client,
    pinned_proxied: Option<reqwest::Client>,
    pinned_direct: Option<reqwest::Client>,
    recorder: Arc<FailureRecorder>,
    digest_state: Mutex<DigestState>,
}

impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient")
            .field("config", &self.config)
            .finish()
    }
}

impl HttpClient {
    /// Creates a client with no credential origin: credentials and pinning
    /// are never applied to requests made by this client.
    pub fn new(config: HttpConfig) -> Result<Arc<Self>, ProtocolError> {
        Self::build(config, None)
    }

    /// Creates a client bound to the origin of `origin_url`. Credentials,
    /// custom headers, and certificate pinning apply only to that origin.
    pub fn new_for_url(config: HttpConfig, origin_url: &str) -> Result<Arc<Self>, ProtocolError> {
        let url = Self::parse_url(origin_url)?;
        let origin = origin_from_url(&url).ok_or_else(|| {
            ProtocolError::InvalidUrl("credential origin has no host".to_string())
        })?;
        Self::build(config, Some(origin))
    }

    /// Creates a client bound to a parsed origin URL.
    pub fn new_for_origin(
        config: HttpConfig,
        origin_url: &Url,
    ) -> Result<Arc<Self>, ProtocolError> {
        validate_url(origin_url)?;
        let origin = origin_from_url(origin_url).ok_or_else(|| {
            ProtocolError::InvalidUrl("credential origin has no host".to_string())
        })?;
        Self::build(config, Some(origin))
    }

    fn build(config: HttpConfig, origin: Option<Origin>) -> Result<Arc<Self>, ProtocolError> {
        let pin = config
            .pinned_cert_sha256
            .as_deref()
            .map(parse_fingerprint)
            .transpose()?;
        let recorder = Arc::new(FailureRecorder {
            system: Mutex::new(None),
            pinned: Mutex::new(None),
        });
        let normal_tls =
            verifier_with_recorder(None, Arc::clone(&recorder), &config.extra_root_certificates)?;
        let pinned_tls = match pin {
            Some(pin) => Some(verifier_with_recorder(
                Some(pin),
                Arc::clone(&recorder),
                &config.extra_root_certificates,
            )?),
            None => None,
        };
        let timeout = config.timeout;
        let normal_proxied = build_reqwest_client(normal_tls.clone(), timeout, false)?;
        let normal_direct = build_reqwest_client(normal_tls, timeout, true)?;
        let (pinned_proxied, pinned_direct) = match pinned_tls {
            Some(tls) => (
                Some(build_reqwest_client(tls.clone(), timeout, false)?),
                Some(build_reqwest_client(tls, timeout, true)?),
            ),
            None => (None, None),
        };
        Ok(Arc::new(Self {
            config,
            origin,
            normal_proxied,
            normal_direct,
            pinned_proxied,
            pinned_direct,
            recorder,
            digest_state: Mutex::new(DigestState::default()),
        }))
    }

    /// Client configuration.
    pub fn config(&self) -> &HttpConfig {
        &self.config
    }

    /// Parses and validates an HTTP(S) URL, rejecting embedded credentials.
    pub fn parse_url(input: &str) -> Result<Url, ProtocolError> {
        let url = Url::parse(input)
            .map_err(|err| ProtocolError::InvalidUrl(format!("malformed URL: {err}")))?;
        validate_url(&url)?;
        Ok(url)
    }

    fn client_for(&self, url: &Url) -> &reqwest::Client {
        let pinned_origin = self.origin.as_ref().is_some_and(|origin| {
            exact_origin_match(origin, url)
                || (origin.scheme == "http"
                    && url.scheme() == "https"
                    && origin.host == url_host_key(url))
        });
        let use_pinned = pinned_origin && self.pinned_direct.is_some();
        let direct = is_local_host(url.host());
        if use_pinned {
            if direct {
                self.pinned_direct.as_ref().expect("pinned client exists")
            } else {
                self.pinned_proxied.as_ref().expect("pinned client exists")
            }
        } else if direct {
            &self.normal_direct
        } else {
            &self.normal_proxied
        }
    }

    fn credentials_allowed_for(&self, url: &Url) -> bool {
        self.origin
            .as_ref()
            .is_some_and(|origin| credentials_allowed(origin, url))
    }

    /// Sends a request with manual redirects, auth, and body handling.
    pub(crate) async fn send_from(
        &self,
        method: Method,
        initial_url: &Url,
        headers: &[(String, String)],
        body: Option<Bytes>,
    ) -> Result<HttpResponse, ProtocolError> {
        let mut digest_retries = 0u8;
        let mut used_cached_digest = false;
        loop {
            let result = self
                .send_chain(method.clone(), initial_url, headers, body.as_ref())
                .await?;
            if result.response.status() == StatusCode::UNAUTHORIZED {
                if matches!(self.config.auth, Auth::Digest { .. })
                    && self.credentials_allowed_for(initial_url)
                    && self.credentials_allowed_for(&result.final_url)
                {
                    if let Some(challenge) = parse_digest_challenge(result.response.headers()) {
                        let stale = challenge.stale;
                        let should_retry = if used_cached_digest { stale } else { true };
                        if should_retry && digest_retries < 2 {
                            {
                                let mut state = crate::lock(&self.digest_state);
                                store_digest_challenge(&mut state, challenge);
                            }
                            used_cached_digest = true;
                            digest_retries += 1;
                            continue;
                        }
                    }
                }
                return Err(ProtocolError::Unauthorized);
            }
            return Ok(result);
        }
    }

    async fn send_chain(
        &self,
        method: Method,
        initial_url: &Url,
        headers: &[(String, String)],
        body: Option<&Bytes>,
    ) -> Result<HttpResponse, ProtocolError> {
        let mut current = initial_url.clone();
        let mut redirects = 0usize;
        loop {
            let mut req = self
                .client_for(&current)
                .request(method.clone(), current.clone());
            req = req.header(ACCEPT_ENCODING, "identity");
            req = req.header(reqwest::header::USER_AGENT, "Velox/0.1");
            for (name, value) in headers {
                req = req.header(header_name(name)?, header_value(value.as_bytes(), name)?);
            }
            if self.credentials_allowed_for(&current) {
                req = self.apply_auth(req, &method, &current)?;
            }
            if let Some(body) = body {
                req = req.body(body.clone());
            }
            let response = match timeout(self.config.timeout, req.send()).await {
                Err(_) => return Err(ProtocolError::Timeout(self.config.timeout)),
                Ok(Err(err)) => return Err(self.map_send_error(err, &current)),
                Ok(Ok(response)) => response,
            };
            let status = response.status();
            if is_redirect_status(status) {
                if let Some(location) = response.headers().get(LOCATION) {
                    if redirects >= self.config.max_redirects {
                        return Err(ProtocolError::InvalidResponse(
                            "too many redirects".to_string(),
                        ));
                    }
                    let location = std::str::from_utf8(location.as_bytes()).map_err(|_| {
                        ProtocolError::InvalidResponse("invalid Location header".to_string())
                    })?;
                    let mut next = current.join(location).map_err(|err| {
                        ProtocolError::InvalidResponse(format!("invalid redirect target: {err}"))
                    })?;
                    validate_url(&next)?;
                    if current.scheme() == "https" && next.scheme() != "https" {
                        if is_slash_only_downgrade(&current, &next) {
                            let mut fixed = current.clone();
                            let mut path = current.path().to_string();
                            path.push('/');
                            fixed.set_path(&path);
                            next = fixed;
                        } else {
                            return Err(ProtocolError::InvalidResponse(
                                "refusing redirect from https to http".to_string(),
                            ));
                        }
                    }
                    redirects += 1;
                    current = next;
                    continue;
                }
            }
            return Ok(HttpResponse {
                final_url: current,
                response,
                timeout: self.config.timeout,
            });
        }
    }

    fn apply_auth(
        &self,
        req: RequestBuilder,
        method: &Method,
        url: &Url,
    ) -> Result<RequestBuilder, ProtocolError> {
        Ok(match &self.config.auth {
            Auth::None => req,
            Auth::Basic { username, password } => {
                let encoded = base64::engine::general_purpose::STANDARD
                    .encode(format!("{username}:{password}").as_bytes());
                req.header(
                    AUTHORIZATION,
                    header_value(format!("Basic {encoded}").as_bytes(), "authorization")?,
                )
            }
            Auth::Bearer { token } => req.header(
                AUTHORIZATION,
                header_value(format!("Bearer {token}").as_bytes(), "authorization")?,
            ),
            Auth::Headers(headers) => {
                let mut req = req;
                for (name, value) in headers {
                    req = req.header(header_name(name)?, header_value(value.as_bytes(), name)?);
                }
                req
            }
            Auth::Digest { .. } => {
                if let Some(header) = self.digest_authorization(method, url)? {
                    req.header(
                        AUTHORIZATION,
                        header_value(header.as_bytes(), "authorization")?,
                    )
                } else {
                    req
                }
            }
        })
    }

    fn digest_authorization(
        &self,
        method: &Method,
        url: &Url,
    ) -> Result<Option<String>, ProtocolError> {
        let Auth::Digest { username, password } = &self.config.auth else {
            return Ok(None);
        };
        let (challenge, nc, cnonce, _) = {
            let mut state = crate::lock(&self.digest_state);
            let challenge = match &state.challenge {
                Some(challenge) => challenge.clone(),
                None => return Ok(None),
            };
            let count = state.counts.entry(challenge.nonce.clone()).or_insert(0);
            *count = count.wrapping_add(1);
            let nc = *count;
            drop(state);
            (challenge, nc, uuid::Uuid::new_v4().simple().to_string(), ())
        };
        let mut uri = url.path().to_string();
        if let Some(query) = url.query() {
            uri.push('?');
            uri.push_str(query);
        }
        let algo = challenge.algorithm;
        let mut ha1 = algo.hash(format!("{username}:{}:{password}", challenge.realm).as_bytes());
        if algo.is_sess() {
            ha1 = algo.hash(format!("{ha1}:{}:{cnonce}", challenge.nonce).as_bytes());
        }
        let ha2 = algo.hash(format!("{}:{uri}", method.as_str()).as_bytes());
        let nc_hex = format!("{nc:08x}");
        let response = if challenge.qop_auth {
            algo.hash(format!("{ha1}:{}:{nc_hex}:{cnonce}:auth:{ha2}", challenge.nonce).as_bytes())
        } else {
            algo.hash(format!("{ha1}:{}:{ha2}", challenge.nonce).as_bytes())
        };
        let mut header = format!(
            "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm={}, response=\"{}\"",
            quote_digest(username),
            quote_digest(&challenge.realm),
            quote_digest(&challenge.nonce),
            quote_digest(&uri),
            algo.name(),
            response
        );
        if let Some(opaque) = &challenge.opaque {
            header.push_str(&format!(", opaque=\"{}\"", quote_digest(opaque)));
        }
        if challenge.qop_auth {
            header.push_str(&format!(", qop=auth, nc={nc_hex}, cnonce=\"{cnonce}\""));
        } else if algo.is_sess() {
            header.push_str(&format!(", cnonce=\"{cnonce}\""));
        }
        Ok(Some(header))
    }

    fn map_send_error(&self, err: reqwest::Error, url: &Url) -> ProtocolError {
        let host = url_host_key(url);
        if let Some(info) = self.recorder.take(&host) {
            return ProtocolError::CertificateUntrusted(info);
        }
        if err.is_timeout() {
            return ProtocolError::Timeout(self.config.timeout);
        }
        if err.is_body() || err.is_decode() {
            return ProtocolError::Interrupted("connection interrupted during request".to_string());
        }
        ProtocolError::Unreachable("could not connect to server".to_string())
    }

    /// Sends a request without treating authentication challenges as errors
    /// and returns status, redirect target, and challenge headers.
    pub async fn probe(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Bytes>,
    ) -> Result<HttpProbe, ProtocolError> {
        let url = Self::parse_url(url)?;
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|_| ProtocolError::InvalidResponse("invalid HTTP method".into()))?;
        let response = self
            .send_chain(method, &url, headers, body.as_ref())
            .await?;
        let status = response.status().as_u16();
        let www_authenticate = response
            .headers()
            .get_all(WWW_AUTHENTICATE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(|value| value.to_string())
            .collect();
        Ok(HttpProbe {
            final_url: response.final_url.clone(),
            status,
            www_authenticate,
        })
    }

    /// Opens a media source for `url`.
    pub async fn open_media_source(
        self: &Arc<Self>,
        url: &str,
    ) -> Result<HttpMediaSource, ProtocolError> {
        let url = Self::parse_url(url)?;
        HttpMediaSource::open(Arc::clone(self), url).await
    }

    /// Fetches an HTTP(S) resource, enforcing `max_bytes` and a 30 second
    /// overall deadline.
    pub async fn read_small(&self, url: &str, max_bytes: u64) -> Result<Bytes, ProtocolError> {
        let url = Self::parse_url(url)?;
        self.fetch_small(&url, max_bytes).await
    }

    pub(crate) async fn fetch_small(
        &self,
        url: &Url,
        max_bytes: u64,
    ) -> Result<Bytes, ProtocolError> {
        let budget = Duration::from_secs(30);
        let work = async {
            let mut response = self.send_from(Method::GET, url, &[], None).await?;
            let status = response.status();
            if !status.is_success() {
                return Err(status_error(status));
            }
            response.read_body_limited(max_bytes).await
        };
        match timeout(budget, work).await {
            Err(_) => Err(ProtocolError::Timeout(budget)),
            Ok(result) => result,
        }
    }
}

// Digest state is placed on HttpClient via an impl extension to keep the main
// struct readable; see HttpClient::new which initializes it through Default.

fn is_redirect_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

fn validate_url(url: &Url) -> Result<(), ProtocolError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ProtocolError::InvalidUrl(
            "only http and https URLs are supported".to_string(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ProtocolError::InvalidUrl(
            "URL must not contain embedded credentials; supply them separately".to_string(),
        ));
    }
    if url.host_str().is_none() {
        return Err(ProtocolError::InvalidUrl("URL has no host".to_string()));
    }
    Ok(())
}

fn quote_digest(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn parse_digest_challenge(headers: &reqwest::header::HeaderMap) -> Option<DigestChallenge> {
    let mut best: Option<(u8, DigestChallenge)> = None;
    for value in headers.get_all(WWW_AUTHENTICATE).iter() {
        for (scheme, params) in parse_auth_header(value.as_bytes()) {
            if !scheme.eq_ignore_ascii_case("digest") {
                continue;
            }
            let mut map = HashMap::new();
            for (key, val) in params {
                map.insert(key.to_ascii_lowercase(), val);
            }
            let Some(realm) = map.get("realm").cloned() else {
                continue;
            };
            let Some(nonce) = map.get("nonce").cloned() else {
                continue;
            };
            let algorithm_raw = map
                .get("algorithm")
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| "MD5".to_string());
            let algorithm = match algorithm_raw.as_str() {
                "MD5" => DigestAlgorithm::Md5,
                "MD5-SESS" => DigestAlgorithm::Md5Sess,
                "SHA-256" => DigestAlgorithm::Sha256,
                "SHA-256-SESS" => DigestAlgorithm::Sha256Sess,
                _ => continue,
            };
            let qop_auth = match map.get("qop") {
                Some(qop) => qop
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("auth")),
                None => false,
            };
            if map.contains_key("qop") && !qop_auth {
                continue;
            }
            let priority = match algorithm {
                DigestAlgorithm::Sha256 | DigestAlgorithm::Sha256Sess => 3,
                DigestAlgorithm::Md5 | DigestAlgorithm::Md5Sess => 1,
            };
            let challenge = DigestChallenge {
                realm,
                nonce,
                opaque: map.get("opaque").cloned(),
                algorithm,
                qop_auth,
                stale: map
                    .get("stale")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true")),
            };
            if best
                .as_ref()
                .is_none_or(|(existing, _)| priority > *existing)
            {
                best = Some((priority, challenge));
            }
        }
    }
    best.map(|(_, challenge)| challenge)
}

fn decode_header_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => bytes.iter().map(|&byte| byte as char).collect(),
    }
}

fn parse_auth_header(bytes: &[u8]) -> Vec<(String, Vec<(String, String)>)> {
    let mut i = 0usize;
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b','
        {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let token = decode_header_bytes(&bytes[start..i]);
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'=' {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let value = if j < bytes.len() && bytes[j] == b'"' {
                j += 1;
                let mut buf = Vec::new();
                while j < bytes.len() {
                    if bytes[j] == b'\\' && j + 1 < bytes.len() {
                        buf.push(bytes[j + 1]);
                        j += 2;
                    } else if bytes[j] == b'"' {
                        j += 1;
                        break;
                    } else {
                        buf.push(bytes[j]);
                        j += 1;
                    }
                }
                decode_header_bytes(&buf)
            } else {
                let vstart = j;
                while j < bytes.len() && bytes[j] != b',' {
                    j += 1;
                }
                let mut vend = j;
                while vend > vstart && bytes[vend - 1].is_ascii_whitespace() {
                    vend -= 1;
                }
                decode_header_bytes(&bytes[vstart..vend])
            };
            i = j;
            if let Some((_, params)) = out.last_mut() {
                params.push((token, value));
            }
        } else {
            out.push((token, Vec::new()));
            i = j;
        }
    }
    out
}

/// Maps non-success HTTP statuses to protocol errors.
pub(crate) fn status_error(status: StatusCode) -> ProtocolError {
    match status.as_u16() {
        401 => ProtocolError::Unauthorized,
        403 => ProtocolError::PermissionDenied("HTTP 403".to_string()),
        404 | 410 => ProtocolError::NotFound(format!("HTTP {}", status.as_u16())),
        416 => ProtocolError::InvalidRange,
        408 | 425 | 429 | 500..=599 => {
            ProtocolError::Transient(format!("HTTP {}", status.as_u16()))
        }
        _ => ProtocolError::InvalidResponse(format!("unexpected HTTP status {}", status.as_u16())),
    }
}

fn parse_content_range(value: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let total = if total.trim() == "*" {
        None
    } else {
        Some(total.trim().parse::<u64>().ok()?)
    };
    if range == "*" {
        return Some((0, 0, total));
    }
    let (start, end) = range.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let end: u64 = end.trim().parse().ok()?;
    if end < start {
        return None;
    }
    Some((start, end, total))
}

fn parse_content_range_total(value: &str) -> Option<u64> {
    let (_, total) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    if total.trim() == "*" {
        None
    } else {
        total.trim().parse::<u64>().ok()
    }
}

fn header_string(
    headers: &reqwest::header::HeaderMap,
    name: reqwest::header::HeaderName,
) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string())
}

/// Random-access media source backed by HTTP Range requests.
pub struct HttpMediaSource {
    client: Arc<HttpClient>,
    base_url: Url,
    resolved: Mutex<Option<Url>>,
    size: u64,
    content_type: String,
    etag: Option<String>,
    last_modified: Option<String>,
}

impl fmt::Debug for HttpMediaSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpMediaSource")
            .field("size", &self.size)
            .finish()
    }
}

fn content_type_from_headers(headers: &reqwest::header::HeaderMap) -> String {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or(v).trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "application/octet-stream".to_string())
}

fn normalize_etag(value: &str) -> &str {
    let value = value.trim();
    value
        .strip_prefix("W/")
        .or_else(|| value.strip_prefix("w/"))
        .unwrap_or(value)
}

impl HttpMediaSource {
    /// Probes metadata with a single `Range: bytes=0-0` GET request.
    pub async fn open(client: Arc<HttpClient>, url: Url) -> Result<Self, ProtocolError> {
        validate_url(&url)?;
        let headers = vec![("Range".to_string(), "bytes=0-0".to_string())];
        let response = client.send_from(Method::GET, &url, &headers, None).await?;
        let status = response.status();
        if status == StatusCode::RANGE_NOT_SATISFIABLE {
            let empty = response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_total)
                .is_some_and(|total| total == 0);
            if !empty {
                return Err(ProtocolError::InvalidRange);
            }
            return Ok(Self {
                client,
                base_url: url,
                resolved: Mutex::new(Some(response.final_url.clone())),
                size: 0,
                content_type: content_type_from_headers(response.headers()),
                etag: header_string(response.headers(), ETAG),
                last_modified: header_string(response.headers(), LAST_MODIFIED),
            });
        }
        if status == StatusCode::OK {
            // Drop the response without reading its body: this server does
            // not support byte ranges.
            return Err(ProtocolError::RangeNotSupported);
        }
        if status != StatusCode::PARTIAL_CONTENT {
            return Err(status_error(status));
        }
        let content_range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                ProtocolError::InvalidResponse("missing Content-Range header".to_string())
            })?;
        let (start, end, total) = parse_content_range(content_range)
            .ok_or_else(|| ProtocolError::InvalidResponse("invalid Content-Range".to_string()))?;
        let total = total.ok_or_else(|| {
            ProtocolError::InvalidResponse("Content-Range has no total length".to_string())
        })?;
        if start != 0 || end != 0 || total == 0 {
            return Err(ProtocolError::InvalidResponse(
                "unexpected Content-Range for probe".to_string(),
            ));
        }
        Ok(Self {
            client,
            base_url: url,
            resolved: Mutex::new(Some(response.final_url.clone())),
            size: total,
            content_type: content_type_from_headers(response.headers()),
            etag: header_string(response.headers(), ETAG),
            last_modified: header_string(response.headers(), LAST_MODIFIED),
        })
    }

    fn headers_changed(
        &self,
        headers: &reqwest::header::HeaderMap,
        check_content_length: bool,
    ) -> bool {
        if let (Some(response_etag), Some(original)) =
            (header_string(headers, ETAG), self.etag.as_deref())
        {
            if normalize_etag(&response_etag) != normalize_etag(original) {
                return true;
            }
        }
        if let (Some(response_lm), Some(original)) = (
            header_string(headers, LAST_MODIFIED),
            self.last_modified.as_deref(),
        ) {
            if response_lm != original {
                return true;
            }
        }
        if check_content_length {
            if let Some(length) = header_string(headers, CONTENT_LENGTH)
                .and_then(|value| value.trim().parse::<u64>().ok())
            {
                if length != self.size {
                    return true;
                }
            }
        }
        false
    }

    async fn range_from(&self, url: &Url, offset: u64, end: u64) -> Result<Bytes, ProtocolError> {
        let headers = vec![("Range".to_string(), format!("bytes={offset}-{end}"))];
        let mut response = self
            .client
            .send_from(Method::GET, url, &headers, None)
            .await?;
        let status = response.status();
        if status == StatusCode::PRECONDITION_FAILED {
            return Err(ProtocolError::SourceChanged);
        }
        if status == StatusCode::OK {
            if self.headers_changed(response.headers(), true) {
                return Err(ProtocolError::SourceChanged);
            }
            return Err(ProtocolError::RangeNotSupported);
        }
        if status == StatusCode::RANGE_NOT_SATISFIABLE {
            return Err(ProtocolError::InvalidRange);
        }
        if status != StatusCode::PARTIAL_CONTENT {
            return Err(status_error(status));
        }
        let content_range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                ProtocolError::InvalidResponse("missing Content-Range header".to_string())
            })?
            .to_string();
        let (start, range_end, total) = parse_content_range(&content_range)
            .ok_or_else(|| ProtocolError::InvalidResponse("invalid Content-Range".to_string()))?;
        if let Some(total) = total {
            if total != self.size {
                return Err(ProtocolError::SourceChanged);
            }
        }
        if self.headers_changed(response.headers(), false) {
            return Err(ProtocolError::SourceChanged);
        }
        if start != offset || range_end < start || range_end > end {
            return Err(ProtocolError::InvalidResponse(
                "Content-Range does not match requested range".to_string(),
            ));
        }
        let declared = range_end - start + 1;
        let body = response.read_body_limited(declared).await?;
        if body.len() as u64 != declared {
            return Err(ProtocolError::Interrupted(
                "response body shorter than Content-Range".to_string(),
            ));
        }
        *crate::lock(&self.resolved) = Some(response.final_url.clone());
        Ok(body)
    }
}

impl MediaSource for HttpMediaSource {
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

    fn content_length(&self) -> u64 {
        self.size
    }

    fn content_type(&self) -> &str {
        &self.content_type
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            if len == 0 || offset >= self.size {
                return Ok(Bytes::new());
            }
            let end = (offset + len as u64 - 1).min(self.size - 1);
            let cached = crate::lock(&self.resolved).clone();
            if let Some(cached_url) = cached.filter(|u| u != &self.base_url) {
                match self.range_from(&cached_url, offset, end).await {
                    Ok(bytes) => return Ok(bytes),
                    Err(_) => {
                        // Any failure on the cached direct URL invalidates it;
                        // retry once from the original URL before reporting.
                        *crate::lock(&self.resolved) = None;
                    }
                }
            }
            self.range_from(&self.base_url, offset, end).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn local_host_rules_strip_trailing_dot_and_accept_single_label() {
        assert!(is_local_host(Some(Host::Domain("nas"))));
        assert!(is_local_host(Some(Host::Domain("nas."))));
        assert!(is_local_host(Some(Host::Domain("synology."))));
        assert!(is_local_host(Some(Host::Domain("localhost."))));
        assert!(is_local_host(Some(Host::Domain("box.local"))));
        assert!(!is_local_host(Some(Host::Domain("example.com"))));
        assert!(!is_local_host(Some(Host::Domain("example.com."))));
        assert!(!is_local_host(Some(Host::Domain("public.example.org."))));
        assert!(is_local_host(Some(Host::Ipv4(Ipv4Addr::new(
            192, 168, 1, 2
        )))));
        assert!(!is_local_host(Some(Host::Ipv4(Ipv4Addr::new(8, 8, 8, 8)))));
    }

    #[test]
    fn origin_credentials_bind_to_origin_with_default_http_https_exception() {
        let origin = origin_from_url(&Url::parse("http://nas.local/").unwrap()).unwrap();
        assert!(credentials_allowed(
            &origin,
            &Url::parse("http://nas.local:80/x").unwrap()
        ));
        assert!(credentials_allowed(
            &origin,
            &Url::parse("https://nas.local/x").unwrap()
        ));
        assert!(!credentials_allowed(
            &origin,
            &Url::parse("https://nas.local:8443/x").unwrap()
        ));
        assert!(!credentials_allowed(
            &origin,
            &Url::parse("https://other.local/x").unwrap()
        ));
        assert!(!credentials_allowed(
            &origin,
            &Url::parse("http://nas.local:8080/x").unwrap()
        ));
        let custom = origin_from_url(&Url::parse("https://nas.local:8443/").unwrap()).unwrap();
        assert!(credentials_allowed(
            &custom,
            &Url::parse("https://nas.local:8443/a").unwrap()
        ));
        assert!(!credentials_allowed(
            &custom,
            &Url::parse("https://nas.local:9443/a").unwrap()
        ));
        assert!(!credentials_allowed(
            &custom,
            &Url::parse("http://nas.local/a").unwrap()
        ));
        assert_eq!(
            url_host_key(&Url::parse("https://[::1]:444/").unwrap()),
            "::1"
        );
        assert_eq!(normalize_host_key("[::1]"), "::1");
    }
    #[test]
    fn storing_digest_challenge_keeps_only_current_nonce_counts() {
        let mut state = DigestState::default();
        state.counts.insert("old".to_string(), 7);
        state.counts.insert("current".to_string(), 3);
        store_digest_challenge(
            &mut state,
            DigestChallenge {
                realm: "test".to_string(),
                nonce: "current".to_string(),
                opaque: None,
                algorithm: DigestAlgorithm::Md5,
                qop_auth: true,
                stale: false,
            },
        );
        assert_eq!(state.counts.len(), 1);
        assert_eq!(state.counts.get("current"), Some(&3));
        store_digest_challenge(
            &mut state,
            DigestChallenge {
                realm: "test".to_string(),
                nonce: "next".to_string(),
                opaque: None,
                algorithm: DigestAlgorithm::Md5,
                qop_auth: true,
                stale: false,
            },
        );
        assert!(state.counts.is_empty());
        assert_eq!(state.challenge.as_ref().unwrap().nonce, "next");
    }
}
