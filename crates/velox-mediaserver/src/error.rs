//! Error classification for media server operations.

use thiserror::Error;

/// Classified failure from a media server operation.
///
/// Errors never include access tokens or passwords in their display text.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MediaServerError {
    /// The supplied server address could not be parsed or has an unusable scheme.
    #[error("invalid server address")]
    InvalidAddress,
    /// The server could not be reached or the connection ended unexpectedly.
    #[error("could not connect to the server")]
    Connection,
    /// A request exceeded the configured connect or overall timeout.
    #[error("the request timed out")]
    Timeout,
    /// The server presented a TLS certificate that could not be trusted.
    #[error("the server certificate is not trusted")]
    UntrustedCertificate,
    /// The server presented a certificate whose SHA-256 fingerprint does not match the pinned one.
    #[error("the server certificate changed")]
    CertificateChanged {
        /// Expected SHA-256 fingerprint.
        expected: String,
        /// Certificate presented by the server.
        presented: velox_protocol::CertificateInfo,
    },
    /// No session is available, or the server rejected the session token.
    #[error("not authenticated or session expired")]
    NotAuthenticated,
    /// The login request was rejected because the username or password was wrong.
    #[error("invalid username or password")]
    InvalidCredentials,
    /// The authenticated user is not allowed to perform the operation.
    #[error("permission denied")]
    Forbidden,
    /// The requested server resource does not exist.
    #[error("resource not found")]
    NotFound,
    /// The server answered with an unexpected HTTP status.
    #[error("server returned HTTP status {status}")]
    Server {
        /// HTTP status code returned by the server.
        status: u16,
    },
    /// The server response was not valid JSON or lacked data required for the operation.
    #[error("the server response could not be understood")]
    InvalidResponse,
    /// The server or backend does not support the requested optional feature.
    #[error("the operation is not supported by this server")]
    Unsupported,
    /// A public server address only answered over plain HTTP and needs explicit user consent.
    #[error(
        "server is only reachable over plain HTTP; use an explicit http:// address to continue"
    )]
    PlaintextOnly,
    /// An authenticated request was redirected to a different scheme, host, or port.
    #[error("the server redirected to a different origin")]
    CrossOriginRedirect,
    /// Probing resolved the supplied address to a different server address.
    ///
    /// Raised by [`crate::connect`], [`crate::login`], and [`crate::resume`] before any
    /// login credentials or stored token are sent. Ask the user to confirm `base_url`
    /// and retry with that address.
    #[error("the server address changed to {base_url}")]
    AddressChanged {
        /// Normalized final base URL reported by probing, without query tokens.
        base_url: String,
    },
    /// A probe redirect attempted to downgrade from HTTPS to HTTP.
    #[error("the server redirected from HTTPS to HTTP")]
    InsecureRedirect,
    /// An identifier used as a URL path segment was empty, `.` or `..`.
    #[error("invalid resource identifier")]
    InvalidIdentifier,
    /// The Jellyfin server version is older than the minimum supported version.
    #[error("server version {current} is older than the minimum supported version {minimum}")]
    UnsupportedServerVersion {
        /// Version reported by the server.
        current: String,
        /// Minimum supported version.
        minimum: String,
    },
}
