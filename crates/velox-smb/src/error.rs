use std::time::Duration;

use smb2::types::status::NtStatus;
use smb2::{Error as SmbError, ErrorKind};
use velox_protocol::ProtocolError;

/// Where an SMB failure happened, which decides how transport errors are
/// reported to callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorPhase {
    /// Establishing the TCP connection, negotiating, logging in, or connecting
    /// to the share for a normal operation.
    Connect,
    /// `check()` establishing/reconnecting: a missing share is reported as
    /// `NotFound` for the add-source prompt.
    Check,
    /// Directory listing, stat, small file reads, and other control work.
    Operation,
    /// A read from an open media handle.
    Read,
}

fn connection_loss(phase: ErrorPhase) -> ProtocolError {
    match phase {
        ErrorPhase::Connect | ErrorPhase::Check => {
            ProtocolError::Unreachable("server unreachable".into())
        }
        ErrorPhase::Operation | ErrorPhase::Read => {
            ProtocolError::Interrupted("connection interrupted".into())
        }
    }
}

fn timeout_error(phase: ErrorPhase, timeout: Duration) -> ProtocolError {
    match phase {
        ErrorPhase::Connect | ErrorPhase::Check => {
            ProtocolError::Unreachable("connection timed out".into())
        }
        ErrorPhase::Operation | ErrorPhase::Read => ProtocolError::Timeout(timeout),
    }
}

fn share_missing(phase: ErrorPhase) -> ProtocolError {
    match phase {
        ErrorPhase::Check => ProtocolError::NotFound("resource not found".into()),
        ErrorPhase::Connect | ErrorPhase::Operation | ErrorPhase::Read => {
            ProtocolError::Unreachable("share is not available".into())
        }
    }
}

pub(crate) fn map_smb_error(err: SmbError, phase: ErrorPhase, timeout: Duration) -> ProtocolError {
    if let SmbError::Protocol { status, .. } = &err {
        match *status {
            NtStatus::LOGON_FAILURE
            | NtStatus::ACCOUNT_RESTRICTION
            | NtStatus::INVALID_LOGON_HOURS
            | NtStatus::INVALID_WORKSTATION
            | NtStatus::PASSWORD_EXPIRED
            | NtStatus::ACCOUNT_DISABLED
            | NtStatus::ACCOUNT_EXPIRED
            | NtStatus::PASSWORD_MUST_CHANGE
            | NtStatus::ACCOUNT_LOCKED_OUT => return ProtocolError::Unauthorized,
            NtStatus::ACCESS_DENIED => {
                return ProtocolError::PermissionDenied("access denied".into());
            }
            NtStatus::BAD_NETWORK_NAME | NtStatus::BAD_NETWORK_PATH => {
                return share_missing(phase);
            }
            NtStatus::NO_SUCH_FILE
            | NtStatus::OBJECT_NAME_NOT_FOUND
            | NtStatus::OBJECT_PATH_NOT_FOUND
            | NtStatus::DELETE_PENDING => {
                return ProtocolError::NotFound("resource not found".into());
            }
            NtStatus::NETWORK_NAME_DELETED
            | NtStatus::NETWORK_SESSION_EXPIRED
            | NtStatus::USER_SESSION_DELETED
            | NtStatus::FILE_CLOSED => return connection_loss(phase),
            NtStatus::SHARING_VIOLATION | NtStatus::FILE_LOCK_CONFLICT => {
                return ProtocolError::Transient("resource is in use".into());
            }
            NtStatus::INSUFFICIENT_RESOURCES
            | NtStatus::INSUFF_SERVER_RESOURCES
            | NtStatus::REQUEST_NOT_ACCEPTED => {
                return ProtocolError::Transient("server is busy".into());
            }
            NtStatus::FILE_IS_A_DIRECTORY | NtStatus::NOT_A_DIRECTORY => {
                return ProtocolError::Unsupported("path is not a regular file".into());
            }
            NtStatus::NOT_SUPPORTED
            | NtStatus::NOT_IMPLEMENTED
            | NtStatus::INVALID_DEVICE_REQUEST => {
                return ProtocolError::Unsupported("operation not supported".into());
            }
            NtStatus::OBJECT_NAME_INVALID => {
                return ProtocolError::InvalidPath("invalid SMB name".into());
            }
            NtStatus::CANCELLED => {
                return ProtocolError::Interrupted("request cancelled".into());
            }
            _ => {}
        }
    }

    match &err {
        SmbError::Auth { .. } | SmbError::GuestSessionRefused { .. } => ProtocolError::Unauthorized,
        SmbError::Timeout => timeout_error(phase, timeout),
        SmbError::Disconnected
        | SmbError::SessionExpired
        | SmbError::HandleInvalidated { .. }
        | SmbError::ServerUnresponsive { .. }
        | SmbError::SendFailed { .. }
        | SmbError::SendTimeout { .. }
        | SmbError::CreditStarvation { .. }
        | SmbError::ReconnectFailed { .. } => connection_loss(phase),
        SmbError::HostLookupFailed { .. } | SmbError::ConnectFailed { .. } => {
            ProtocolError::Unreachable("server unreachable".into())
        }
        SmbError::SignatureInvalid { .. }
        | SmbError::NegotiateValidationFailed { .. }
        | SmbError::InvalidData { .. } => {
            ProtocolError::InvalidResponse("invalid SMB response".into())
        }
        SmbError::EncryptionUnavailable { .. } | SmbError::EncryptionRequired => {
            ProtocolError::Unsupported("encryption is not available".into())
        }
        SmbError::Io(io) => match io.kind() {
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
            | std::io::ErrorKind::AddrNotAvailable => connection_loss(phase),
            _ => ProtocolError::Io(std::io::Error::new(io.kind(), "SMB I/O error")),
        },
        _ => map_error_kind(err.kind(), phase, timeout),
    }
}

fn map_error_kind(kind: ErrorKind, phase: ErrorPhase, timeout: Duration) -> ProtocolError {
    match kind {
        ErrorKind::AuthRequired | ErrorKind::SigningRequired | ErrorKind::GuestSessionRefused => {
            ProtocolError::Unauthorized
        }
        ErrorKind::AccessDenied => ProtocolError::PermissionDenied("access denied".into()),
        ErrorKind::NotFound => ProtocolError::NotFound("resource not found".into()),
        ErrorKind::SharingViolation => ProtocolError::Transient("resource is in use".into()),
        ErrorKind::TimedOut => timeout_error(phase, timeout),
        ErrorKind::ConnectionLost => connection_loss(phase),
        ErrorKind::HostLookupFailed => ProtocolError::Unreachable("server unreachable".into()),
        ErrorKind::Unsupported => ProtocolError::Unsupported("operation not supported".into()),
        ErrorKind::SignatureInvalid
        | ErrorKind::NegotiateValidationFailed
        | ErrorKind::InvalidData => ProtocolError::InvalidResponse("invalid SMB response".into()),
        ErrorKind::Cancelled => ProtocolError::Interrupted("request cancelled".into()),
        ErrorKind::IsADirectory | ErrorKind::NotADirectory => {
            ProtocolError::Unsupported("path is not a regular file".into())
        }
        ErrorKind::DfsTargetUnreachable | ErrorKind::DfsReferral => {
            ProtocolError::Unreachable("server unreachable".into())
        }
        _ => ProtocolError::InvalidResponse("SMB request failed".into()),
    }
}

/// Recreates a protocol error for sharing a connect failure with other
/// waiters. Used only inside this crate for retryable connect paths.
pub(crate) fn duplicate_protocol_error(err: &ProtocolError) -> ProtocolError {
    match err {
        ProtocolError::Io(io) => ProtocolError::Io(std::io::Error::new(io.kind(), io.to_string())),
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
        ProtocolError::NotSupportedServer(msg) => ProtocolError::NotSupportedServer(msg.clone()),
        ProtocolError::ShareListingDenied => ProtocolError::ShareListingDenied,
        ProtocolError::RangeNotSupported => ProtocolError::RangeNotSupported,
        ProtocolError::TooLarge(msg) => ProtocolError::TooLarge(msg.clone()),
        ProtocolError::KeychainLocked => ProtocolError::KeychainLocked,
        ProtocolError::KeychainUnavailable => ProtocolError::KeychainUnavailable,
    }
}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
