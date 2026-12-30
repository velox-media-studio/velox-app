//! Errors crossing the native boundary. They never carry passwords or full
//! addresses.

use velox_sources::{AddressErrorCode, SourceError};

/// Failure while opening or configuring the core.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiCoreError {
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

/// Certificate details shown before the user decides to trust a server.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCertificate {
    pub sha256: String,
    pub subject: String,
    pub not_before: String,
    pub not_after: String,
}

impl From<velox_protocol::CertificateInfo> for FfiCertificate {
    fn from(value: velox_protocol::CertificateInfo) -> Self {
        Self {
            sha256: value.sha256,
            subject: value.subject,
            not_before: value.not_before,
            not_after: value.not_after,
        }
    }
}

/// Why an address was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAddressProblem {
    Empty,
    InvalidSyntax,
    InvalidScheme,
    MissingHost,
    InvalidPort,
    InvalidPath,
    UnsupportedKind,
    InvalidCredentials,
}

impl From<AddressErrorCode> for FfiAddressProblem {
    fn from(value: AddressErrorCode) -> Self {
        match value {
            AddressErrorCode::Empty => Self::Empty,
            AddressErrorCode::InvalidSyntax => Self::InvalidSyntax,
            AddressErrorCode::InvalidScheme => Self::InvalidScheme,
            AddressErrorCode::MissingHost => Self::MissingHost,
            AddressErrorCode::InvalidPort => Self::InvalidPort,
            AddressErrorCode::InvalidPath => Self::InvalidPath,
            AddressErrorCode::UnsupportedKind => Self::UnsupportedKind,
            AddressErrorCode::InvalidCredentials => Self::InvalidCredentials,
        }
    }
}

/// One case per reason a source operation can fail.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiSourceError {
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
    CertificateUntrusted { certificate: FfiCertificate },
    #[error("server certificate changed")]
    CertificateChanged {
        expected: Vec<String>,
        presented: FfiCertificate,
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
    InvalidAddress { problem: FfiAddressProblem },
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

impl From<SourceError> for FfiSourceError {
    fn from(value: SourceError) -> Self {
        match value {
            SourceError::Offline => Self::Offline,
            SourceError::TemporarilyUnavailable => Self::TemporarilyUnavailable,
            SourceError::WrongPassword => Self::WrongPassword,
            SourceError::PermissionDenied { account } => Self::PermissionDenied { account },
            SourceError::NotFound => Self::NotFound,
            SourceError::CertificateUntrusted(info) => Self::CertificateUntrusted {
                certificate: info.into(),
            },
            SourceError::CertificateChanged {
                expected,
                presented,
            } => Self::CertificateChanged {
                expected,
                presented: presented.into(),
            },
            SourceError::ShareListingDenied => Self::ShareListingDenied,
            SourceError::NotAServer => Self::NotAServer,
            SourceError::Unsupported => Self::Unsupported,
            SourceError::KeychainLocked => Self::KeychainLocked,
            SourceError::KeychainUnavailable => Self::KeychainUnavailable,
            SourceError::InvalidAddress { code } => Self::InvalidAddress {
                problem: code.into(),
            },
            SourceError::AlreadyExists { source_id } => Self::AlreadyExists { source_id },
            SourceError::SourceRemoved => Self::SourceRemoved,
            SourceError::Cancelled => Self::Cancelled,
            SourceError::Storage(_) => Self::Storage,
            SourceError::Other => Self::Other,
        }
    }
}

impl From<velox_storage::StorageError> for FfiSourceError {
    fn from(value: velox_storage::StorageError) -> Self {
        SourceError::from(value).into()
    }
}
