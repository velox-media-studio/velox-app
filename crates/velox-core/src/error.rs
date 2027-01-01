//! Errors returned by the application core orchestration layer.

use velox_protocol::CertificateInfo;
use velox_sources::ServerProblem;
use velox_sources::{AddressErrorCode, SourceError};

/// Failure while opening or configuring the core.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoreError {
    /// The database could not be opened or written.
    #[error("storage error")]
    Storage,
    /// A configuration value was rejected.
    #[error("invalid argument: {field}")]
    InvalidArgument { field: String },
    /// The core was closed.
    #[error("core is closed")]
    Closed,
}

/// One case per reason a source or core-backed playback operation can fail.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoreSourceError {
    #[error("source is offline")]
    Offline,
    #[error("server is temporarily unavailable")]
    TemporarilyUnavailable,
    #[error("authentication failed")]
    WrongPassword,
    #[error("permission denied")]
    PermissionDenied { account: Option<String> },
    #[error("not found")]
    NotFound,
    #[error("certificate is not trusted")]
    CertificateUntrusted { certificate: CertificateInfo },
    #[error("server certificate changed")]
    CertificateChanged {
        expected: Vec<String>,
        presented: CertificateInfo,
    },
    #[error("server does not allow listing shares")]
    ShareListingDenied,
    #[error("not a supported server")]
    NotAServer,
    #[error("unsupported")]
    Unsupported,
    #[error("credential store is locked")]
    KeychainLocked,
    #[error("credential store is unavailable")]
    KeychainUnavailable,
    #[error("invalid address")]
    InvalidAddress { problem: AddressErrorCode },
    #[error("source already exists")]
    AlreadyExists { source_id: u64 },
    #[error("source was removed")]
    SourceRemoved,
    #[error("operation cancelled")]
    Cancelled,
    #[error("storage error")]
    Storage,
    #[error("core is closed")]
    Closed,
    #[error("source operation failed")]
    Other,
}

impl From<SourceError> for CoreSourceError {
    fn from(value: SourceError) -> Self {
        match value {
            SourceError::Offline => Self::Offline,
            SourceError::TemporarilyUnavailable => Self::TemporarilyUnavailable,
            SourceError::WrongPassword => Self::WrongPassword,
            SourceError::PermissionDenied { account } => Self::PermissionDenied { account },
            SourceError::NotFound => Self::NotFound,
            SourceError::CertificateUntrusted(certificate) => {
                Self::CertificateUntrusted { certificate }
            }
            SourceError::CertificateChanged {
                expected,
                presented,
            } => Self::CertificateChanged {
                expected,
                presented,
            },
            SourceError::ShareListingDenied => Self::ShareListingDenied,
            SourceError::NotAServer => Self::NotAServer,
            SourceError::Unsupported => Self::Unsupported,
            SourceError::KeychainLocked => Self::KeychainLocked,
            SourceError::KeychainUnavailable => Self::KeychainUnavailable,
            SourceError::InvalidAddress { code } => Self::InvalidAddress { problem: code },
            SourceError::AlreadyExists { source_id } => Self::AlreadyExists { source_id },
            SourceError::SourceRemoved => Self::SourceRemoved,
            SourceError::Cancelled => Self::Cancelled,
            SourceError::Storage(_) => Self::Storage,
            SourceError::Other => Self::Other,
            // The reason is kept beside the error; see `server_failure`.
            SourceError::Server(problem) => match problem {
                ServerProblem::TooOld { .. } => Self::Unsupported,
                ServerProblem::AccountDisabled => Self::PermissionDenied { account: None },
                ServerProblem::TimedOut => Self::Offline,
                ServerProblem::AddressChanged { .. } | ServerProblem::DifferentServer => {
                    Self::Other
                }
            },
        }
    }
}

impl From<velox_storage::StorageError> for CoreSourceError {
    fn from(value: velox_storage::StorageError) -> Self {
        SourceError::from(value).into()
    }
}
