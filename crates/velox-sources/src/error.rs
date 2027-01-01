use crate::media_server::ServerProblem;
use std::fmt;

use velox_protocol::CertificateInfo;

/// Broad reason why a source address was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AddressErrorCode {
    Empty,
    InvalidSyntax,
    InvalidScheme,
    MissingHost,
    InvalidPort,
    InvalidPath,
    UnsupportedKind,
    InvalidCredentials,
}

/// Error category for source operations. Error values never contain secrets,
/// addresses, paths, or user names in `Debug`/`Display` output.
#[derive(Clone, PartialEq, Eq)]
pub enum SourceError {
    Offline,
    TemporarilyUnavailable,
    WrongPassword,
    PermissionDenied {
        account: Option<String>,
    },
    NotFound,
    CertificateUntrusted(CertificateInfo),
    CertificateChanged {
        expected: Vec<String>,
        presented: CertificateInfo,
    },
    ShareListingDenied,
    NotAServer,
    Unsupported,
    KeychainLocked,
    KeychainUnavailable,
    InvalidAddress {
        code: AddressErrorCode,
    },
    AlreadyExists {
        source_id: u64,
    },
    SourceRemoved,
    Cancelled,
    /// A media server said more than the other cases can.
    Server(crate::media_server::ServerProblem),
    Storage(String),
    Other,
}

impl SourceError {
    pub fn address_code(&self) -> Option<AddressErrorCode> {
        match self {
            SourceError::InvalidAddress { code } => Some(*code),
            _ => None,
        }
    }

    pub fn account_name(&self) -> Option<&str> {
        match self {
            SourceError::PermissionDenied { account } => account.as_deref(),
            _ => None,
        }
    }

    pub fn category_name(&self) -> &'static str {
        match self {
            SourceError::Offline => "offline",
            SourceError::TemporarilyUnavailable => "temporarily_unavailable",
            SourceError::WrongPassword => "wrong_password",
            SourceError::PermissionDenied { .. } => "permission_denied",
            SourceError::NotFound => "not_found",
            SourceError::CertificateUntrusted(_) => "certificate_untrusted",
            SourceError::CertificateChanged { .. } => "certificate_changed",
            SourceError::ShareListingDenied => "share_listing_denied",
            SourceError::NotAServer => "not_a_server",
            SourceError::Unsupported => "unsupported",
            SourceError::KeychainLocked => "keychain_locked",
            SourceError::KeychainUnavailable => "keychain_unavailable",
            SourceError::InvalidAddress { .. } => "invalid_address",
            SourceError::AlreadyExists { .. } => "already_exists",
            SourceError::SourceRemoved => "source_removed",
            SourceError::Cancelled => "cancelled",
            SourceError::Server(problem) => match problem {
                ServerProblem::AddressChanged { .. } => "address_changed",
                ServerProblem::TooOld { .. } => "server_too_old",
                ServerProblem::AccountDisabled => "account_disabled",
                ServerProblem::TimedOut => "timed_out",
                ServerProblem::DifferentServer => "different_server",
            },
            SourceError::Storage(_) => "storage",
            SourceError::Other => "other",
        }
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::PermissionDenied { .. } => write!(f, "permission denied"),
            SourceError::InvalidAddress { code } => write!(f, "invalid address ({code:?})"),
            SourceError::AlreadyExists { source_id } => {
                write!(f, "source already exists: {source_id}")
            }
            SourceError::CertificateUntrusted(info) => {
                write!(f, "certificate is not trusted: sha256={}", info.sha256)
            }
            SourceError::CertificateChanged { presented, .. } => {
                write!(f, "server certificate changed: sha256={}", presented.sha256)
            }
            SourceError::Storage(_) => write!(f, "storage error"),
            other => match other.category_name() {
                "offline" => write!(f, "source is offline"),
                "temporarily_unavailable" => write!(f, "server is temporarily unavailable"),
                "wrong_password" => write!(f, "authentication failed"),
                "not_found" => write!(f, "resource not found"),
                "share_listing_denied" => write!(f, "server does not allow listing shares"),
                "not_a_server" => write!(f, "not a supported server"),
                "unsupported" => write!(f, "unsupported"),
                "keychain_locked" => write!(f, "credential store is locked"),
                "keychain_unavailable" => write!(f, "credential store is unavailable"),
                "source_removed" => write!(f, "source was removed"),
                "cancelled" => write!(f, "operation cancelled"),
                "address_changed" => write!(f, "server is at another address"),
                "server_too_old" => write!(f, "server version is too old"),
                "account_disabled" => write!(f, "account is disabled"),
                "timed_out" => write!(f, "server did not answer in time"),
                "different_server" => write!(f, "a different server answers at this address"),
                _ => write!(f, "source operation failed"),
            },
        }
    }
}

impl std::error::Error for SourceError {}

// Manual Debug so account names never leak into logs.
impl fmt::Debug for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::PermissionDenied { .. } => f.write_str("PermissionDenied"),
            SourceError::CertificateUntrusted(info) => f
                .debug_struct("CertificateUntrusted")
                .field("sha256", &info.sha256)
                .finish(),
            SourceError::CertificateChanged {
                expected,
                presented,
            } => f
                .debug_struct("CertificateChanged")
                .field("expected_count", &expected.len())
                .field("sha256", &presented.sha256)
                .finish(),
            SourceError::InvalidAddress { code } => f
                .debug_struct("InvalidAddress")
                .field("code", code)
                .finish(),
            SourceError::AlreadyExists { source_id } => f
                .debug_struct("AlreadyExists")
                .field("source_id", source_id)
                .finish(),
            SourceError::Storage(_) => f.write_str("Storage"),
            other => f.write_str(other.category_name()),
        }
    }
}

impl From<velox_storage::StorageError> for SourceError {
    fn from(value: velox_storage::StorageError) -> Self {
        match value {
            velox_storage::StorageError::DuplicateSource { id } => {
                SourceError::AlreadyExists { source_id: id }
            }
            velox_storage::StorageError::NotFound { .. } => SourceError::NotFound,
            velox_storage::StorageError::InvalidData(message) => SourceError::Storage(message),
            velox_storage::StorageError::InvalidState(message) => SourceError::Storage(message),
            velox_storage::StorageError::Sql(err) => SourceError::Storage(format!(
                "sqlite error code {}",
                err.sqlite_error_code().map(|c| c as i64).unwrap_or(-1)
            )),
            velox_storage::StorageError::UnsupportedSchemaVersion { .. } => {
                SourceError::Storage("unsupported database version".into())
            }
            velox_storage::StorageError::Superseded => {
                SourceError::Storage("superseded by a newer search".into())
            }
            velox_storage::StorageError::LockPoisoned => {
                SourceError::Storage("database lock poisoned".into())
            }
        }
    }
}
