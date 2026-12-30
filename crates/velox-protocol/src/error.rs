use std::time::Duration;
use thiserror::Error;

/// Metadata for a server certificate that failed validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateInfo {
    /// Lowercase hexadecimal SHA-256 fingerprint of the leaf certificate DER.
    pub sha256: String,
    /// Subject distinguished name as reported by the certificate.
    pub subject: String,
    /// Start of the certificate validity period.
    pub not_before: String,
    /// End of the certificate validity period.
    pub not_after: String,
}

impl std::fmt::Display for CertificateInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "sha256={}, subject={}, valid {} to {}",
            self.sha256, self.subject, self.not_before, self.not_after
        )
    }
}

/// Broad category of a [`ProtocolError`], suitable for UI display and matching
/// without carrying the full error payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCategory {
    /// Underlying I/O failure.
    Io,
    /// Missing credentials or rejected credentials.
    Unauthorized,
    /// Authenticated but not allowed to access the resource.
    PermissionDenied,
    /// The resource does not exist.
    NotFound,
    /// DNS resolution or connection establishment failed.
    Unreachable,
    /// An operation exceeded its time budget.
    Timeout,
    /// An established transfer was interrupted mid-stream.
    Interrupted,
    /// The resource changed since it was opened (size or ETag changed).
    SourceChanged,
    /// The protocol or feature is not supported.
    Unsupported,
    /// The peer returned a malformed or unexpected response.
    InvalidResponse,
    /// The requested byte range is not satisfiable.
    InvalidRange,
    /// A temporarily unavailable server or rate limit.
    Transient,
    /// TLS certificate validation failed.
    CertificateUntrusted,
    /// A size or entry limit was exceeded.
    TooLarge,
}

/// Error type shared by all [`MediaSource`](crate::MediaSource) implementations.
#[derive(Debug, Error)]
pub enum ProtocolError {
    /// Underlying I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The source requires authentication or rejected the supplied credentials.
    #[error("unauthorized")]
    Unauthorized,
    /// Access to the resource was denied: `{0}`.
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    /// The resource was not found: `{0}`.
    #[error("not found: {0}")]
    NotFound(String),
    /// The host or endpoint could not be reached: `{0}`.
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// The operation timed out after the given duration.
    #[error("timed out after {0:?}")]
    Timeout(Duration),
    /// An established transfer was interrupted: `{0}`.
    #[error("interrupted: {0}")]
    Interrupted(String),
    /// The file is no longer the same one that was opened (size or ETag changed).
    #[error("source changed since it was opened")]
    SourceChanged,
    /// The requested feature or protocol is unsupported: `{0}`.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The peer sent an invalid or unexpected response: `{0}`.
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    /// The requested byte range is invalid or not satisfiable.
    #[error("invalid range requested")]
    InvalidRange,
    /// The server is temporarily unavailable and the request may be retried.
    #[error("temporarily unavailable: {0}")]
    Transient(String),
    /// The server certificate is not trusted: `{0:?}`.
    #[error("certificate is not trusted: {0}")]
    CertificateUntrusted(CertificateInfo),
    /// The URL is invalid or contains disallowed components: `{0}`.
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    /// The relative path is invalid: `{0}`.
    #[error("invalid path: {0}")]
    InvalidPath(String),
    /// The server does not speak the expected protocol.
    #[error("not a supported server: {0}")]
    NotSupportedServer(String),
    /// The server refused to enumerate its shared folders.
    #[error("share listing denied")]
    ShareListingDenied,
    /// The server ignored a Range request and returned the whole resource.
    #[error("server does not support byte ranges")]
    RangeNotSupported,
    /// A file or response exceeded the allowed size or item limit: `{0}`.
    #[error("too large: {0}")]
    TooLarge(String),
    /// The platform credential store is locked.
    #[error("credential store is locked")]
    KeychainLocked,
    /// The platform credential store is unavailable.
    #[error("credential store is unavailable")]
    KeychainUnavailable,
}

impl ProtocolError {
    /// Returns whether this error is likely to succeed if retried after a delay.
    ///
    /// Network unreachability, timeouts, interrupted transfers, transient
    /// server statuses, and the transient I/O kinds (connection
    /// reset/refused/aborted, timeout, unexpected EOF, network/host
    /// unreachable/down, not connected, address unavailable, would-block, and
    /// interrupted) are transient. Unauthorized, permission, not-found,
    /// source-change, unsupported, invalid response, invalid range, and
    /// certificate errors must fail immediately.
    pub fn is_transient(&self) -> bool {
        match self {
            ProtocolError::Unreachable(_)
            | ProtocolError::Timeout(_)
            | ProtocolError::Interrupted(_)
            | ProtocolError::Transient(_) => true,
            ProtocolError::Io(err) => matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::NetworkUnreachable
                    | std::io::ErrorKind::HostUnreachable
                    | std::io::ErrorKind::NetworkDown
                    | std::io::ErrorKind::NotConnected
                    | std::io::ErrorKind::AddrNotAvailable
                    | std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::Interrupted
            ),
            ProtocolError::Unauthorized
            | ProtocolError::PermissionDenied(_)
            | ProtocolError::NotFound(_)
            | ProtocolError::SourceChanged
            | ProtocolError::Unsupported(_)
            | ProtocolError::InvalidResponse(_)
            | ProtocolError::InvalidRange
            | ProtocolError::CertificateUntrusted(_)
            | ProtocolError::InvalidUrl(_)
            | ProtocolError::InvalidPath(_)
            | ProtocolError::NotSupportedServer(_)
            | ProtocolError::ShareListingDenied
            | ProtocolError::RangeNotSupported
            | ProtocolError::TooLarge(_)
            | ProtocolError::KeychainLocked
            | ProtocolError::KeychainUnavailable => false,
        }
    }

    /// Returns the broad category of this error.
    pub fn category(&self) -> ErrorCategory {
        match self {
            ProtocolError::Io(_) => ErrorCategory::Io,
            ProtocolError::Unauthorized => ErrorCategory::Unauthorized,
            ProtocolError::PermissionDenied(_) => ErrorCategory::PermissionDenied,
            ProtocolError::NotFound(_) => ErrorCategory::NotFound,
            ProtocolError::Unreachable(_) => ErrorCategory::Unreachable,
            ProtocolError::Timeout(_) => ErrorCategory::Timeout,
            ProtocolError::Interrupted(_) => ErrorCategory::Interrupted,
            ProtocolError::SourceChanged => ErrorCategory::SourceChanged,
            ProtocolError::Unsupported(_)
            | ProtocolError::NotSupportedServer(_)
            | ProtocolError::ShareListingDenied
            | ProtocolError::RangeNotSupported => ErrorCategory::Unsupported,
            ProtocolError::InvalidResponse(_)
            | ProtocolError::InvalidUrl(_)
            | ProtocolError::InvalidPath(_) => ErrorCategory::InvalidResponse,
            ProtocolError::InvalidRange => ErrorCategory::InvalidRange,
            ProtocolError::Transient(_) => ErrorCategory::Transient,
            ProtocolError::CertificateUntrusted(_) => ErrorCategory::CertificateUntrusted,
            ProtocolError::TooLarge(_) => ErrorCategory::TooLarge,
            ProtocolError::KeychainLocked | ProtocolError::KeychainUnavailable => {
                ErrorCategory::Unsupported
            }
        }
    }

    /// Recreates an equivalent error so a shared in-flight download failure can
    /// be returned to every waiter without requiring `Clone` on `io::Error`.
    /// Recreates an equivalent error without requiring `Clone` on `io::Error`.
    pub fn duplicate(&self) -> Self {
        match self {
            ProtocolError::Io(err) => {
                ProtocolError::Io(std::io::Error::new(err.kind(), err.to_string()))
            }
            ProtocolError::Unauthorized => ProtocolError::Unauthorized,
            ProtocolError::PermissionDenied(msg) => ProtocolError::PermissionDenied(msg.clone()),
            ProtocolError::NotFound(msg) => ProtocolError::NotFound(msg.clone()),
            ProtocolError::Unreachable(msg) => ProtocolError::Unreachable(msg.clone()),
            ProtocolError::Timeout(duration) => ProtocolError::Timeout(*duration),
            ProtocolError::Interrupted(msg) => ProtocolError::Interrupted(msg.clone()),
            ProtocolError::SourceChanged => ProtocolError::SourceChanged,
            ProtocolError::Unsupported(msg) => ProtocolError::Unsupported(msg.clone()),
            ProtocolError::InvalidResponse(msg) => ProtocolError::InvalidResponse(msg.clone()),
            ProtocolError::InvalidRange => ProtocolError::InvalidRange,
            ProtocolError::Transient(msg) => ProtocolError::Transient(msg.clone()),
            ProtocolError::CertificateUntrusted(info) => {
                ProtocolError::CertificateUntrusted(info.clone())
            }
            ProtocolError::InvalidUrl(msg) => ProtocolError::InvalidUrl(msg.clone()),
            ProtocolError::InvalidPath(msg) => ProtocolError::InvalidPath(msg.clone()),
            ProtocolError::NotSupportedServer(msg) => {
                ProtocolError::NotSupportedServer(msg.clone())
            }
            ProtocolError::ShareListingDenied => ProtocolError::ShareListingDenied,
            ProtocolError::RangeNotSupported => ProtocolError::RangeNotSupported,
            ProtocolError::TooLarge(msg) => ProtocolError::TooLarge(msg.clone()),
            ProtocolError::KeychainLocked => ProtocolError::KeychainLocked,
            ProtocolError::KeychainUnavailable => ProtocolError::KeychainUnavailable,
        }
    }
}
