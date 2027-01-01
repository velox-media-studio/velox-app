//! Shared TLS certificate verification and SHA-256 fingerprint pinning.
//!
//! Used by HTTP/WebDAV (`velox-protocol`) and media server clients
//! (`velox-mediaserver`) so every HTTPS backend shares the same certificate
//! trust and pin-change behavior.

use std::fmt;
use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use url::{Host, Url};
use x509_parser::parse_x509_certificate;

use crate::error::{CertificateInfo, ProtocolError};

/// How server TLS certificates should be verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsVerification {
    /// Standard WebPKI root validation (plus any configured extra root CAs).
    System,
    /// Exact SHA-256 leaf certificate fingerprint match.
    Pinned([u8; 32]),
    /// Accept any certificate without verification (legacy / opt-in only).
    DangerAcceptInvalid,
}

/// Captures the leaf certificate presented during a failed TLS handshake so
/// callers can report structured untrusted/changed certificate details.
#[derive(Default)]
pub struct TlsFailureRecorder {
    system: Mutex<Option<(String, CertificateInfo)>>,
    pinned: Mutex<Option<(String, CertificateInfo)>>,
}

impl fmt::Debug for TlsFailureRecorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TlsFailureRecorder")
    }
}

impl TlsFailureRecorder {
    /// Creates an empty recorder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the most recently recorded failed certificate for `host`.
    pub fn take(&self, host: &str) -> Option<CertificateInfo> {
        let host = normalize_host_key(host);
        for slot in [&self.system, &self.pinned] {
            let mut guard = crate::lock(slot);
            if guard.as_ref().is_some_and(|(key, _)| key == &host) {
                return guard.take().map(|(_, info)| info);
            }
        }
        None
    }

    /// Takes the most recently recorded failed certificate for `url`'s host.
    pub fn take_for_url(&self, url: &Url) -> Option<CertificateInfo> {
        self.take(&url_host_key(url))
    }
}

/// Extracts metadata and SHA-256 fingerprint from a DER-encoded X.509 certificate.
pub fn cert_info(cert: &CertificateDer<'_>) -> Option<CertificateInfo> {
    let (_, parsed) = parse_x509_certificate(cert.as_ref()).ok()?;
    let validity = parsed.validity();
    Some(CertificateInfo {
        sha256: hex_bytes(&Sha256::digest(cert.as_ref())),
        subject: parsed.subject().to_string(),
        not_before: validity.not_before.to_string(),
        not_after: validity.not_after.to_string(),
    })
}

/// Formats bytes as lowercase hexadecimal.
pub fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Parses a 64-hex-character SHA-256 fingerprint (ignoring whitespace and colons).
pub fn parse_fingerprint(input: &str) -> Result<[u8; 32], ProtocolError> {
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

/// Normalizes a host string for TLS failure lookups (strips IPv6 brackets and lowercases).
pub fn normalize_host_key(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

/// Extracts a normalized host key from a parsed URL.
pub fn url_host_key(url: &Url) -> String {
    match url.host() {
        Some(Host::Ipv6(ip)) => ip.to_string(),
        Some(Host::Ipv4(ip)) => ip.to_string(),
        Some(Host::Domain(domain)) => domain.to_ascii_lowercase(),
        None => String::new(),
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

/// Builds a `rustls::ClientConfig` enforcing `mode` and recording handshake
/// certificate failures into `recorder`.
#[allow(deprecated)]
pub fn build_client_config(
    mode: TlsVerification,
    recorder: Arc<TlsFailureRecorder>,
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
    let verifier: Arc<dyn ServerCertVerifier> = match mode {
        TlsVerification::Pinned(pin) => Arc::new(SharedPinnedVerifier {
            pin,
            inner,
            provider: Arc::clone(&provider),
            recorder,
        }),
        TlsVerification::System => Arc::new(SharedSystemVerifier {
            inner,
            provider: Arc::clone(&provider),
            recorder,
        }),
        TlsVerification::DangerAcceptInvalid => Arc::new(AcceptAnyVerifier {
            inner,
            provider: Arc::clone(&provider),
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
    recorder: Arc<TlsFailureRecorder>,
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
    recorder: Arc<TlsFailureRecorder>,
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

struct AcceptAnyVerifier {
    inner: Arc<rustls::client::WebPkiServerVerifier>,
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for AcceptAnyVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AcceptAnyVerifier")
    }
}

impl ServerCertVerifier for AcceptAnyVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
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
