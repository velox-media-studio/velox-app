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
mod tests {
    use super::*;
    use smb2::types::Command;
    use velox_protocol::ErrorCategory;

    fn protocol(status: NtStatus, command: Command) -> SmbError {
        SmbError::Protocol { status, command }
    }

    #[test]
    fn auth_failures_are_unauthorized() {
        for status in [
            NtStatus::LOGON_FAILURE,
            NtStatus::ACCOUNT_DISABLED,
            NtStatus::ACCOUNT_LOCKED_OUT,
            NtStatus::PASSWORD_EXPIRED,
        ] {
            let err = map_smb_error(
                protocol(status, Command::SessionSetup),
                ErrorPhase::Connect,
                Duration::from_secs(10),
            );
            assert!(matches!(err, ProtocolError::Unauthorized), "{status:?}");
            assert_eq!(err.to_string(), "unauthorized");
        }
        let guest = map_smb_error(
            SmbError::GuestSessionRefused {
                username: "secret-user".into(),
                anonymous: false,
            },
            ErrorPhase::Connect,
            Duration::from_secs(10),
        );
        assert!(matches!(guest, ProtocolError::Unauthorized));
        assert!(!guest.to_string().contains("secret-user"));
    }

    #[test]
    fn permission_not_found_and_busy_map_as_specified() {
        let cases = [
            (NtStatus::ACCESS_DENIED, ErrorCategory::PermissionDenied),
            (NtStatus::OBJECT_NAME_NOT_FOUND, ErrorCategory::NotFound),
            (NtStatus::DELETE_PENDING, ErrorCategory::NotFound),
            (NtStatus::SHARING_VIOLATION, ErrorCategory::Transient),
            (NtStatus::FILE_LOCK_CONFLICT, ErrorCategory::Transient),
            (NtStatus::BAD_NETWORK_NAME, ErrorCategory::Unreachable),
            (NtStatus::BAD_NETWORK_PATH, ErrorCategory::Unreachable),
        ];
        for (status, category) in cases {
            let err = map_smb_error(
                protocol(status, Command::Create),
                ErrorPhase::Operation,
                Duration::from_secs(10),
            );
            assert_eq!(err.category(), category, "{status:?}");
            assert!(!err.to_string().contains("secret-user"));
        }
        for status in [NtStatus::BAD_NETWORK_NAME, NtStatus::BAD_NETWORK_PATH] {
            let err = map_smb_error(
                protocol(status, Command::TreeConnect),
                ErrorPhase::Check,
                Duration::from_secs(10),
            );
            assert_eq!(err.category(), ErrorCategory::NotFound, "{status:?}");
        }
    }

    #[test]
    fn phase_decides_transport_timeout_mapping() {
        let connect = map_smb_error(
            SmbError::Disconnected,
            ErrorPhase::Connect,
            Duration::from_secs(10),
        );
        assert!(matches!(connect, ProtocolError::Unreachable(_)));

        let read = map_smb_error(
            SmbError::Disconnected,
            ErrorPhase::Read,
            Duration::from_secs(10),
        );
        assert!(matches!(read, ProtocolError::Interrupted(_)));

        let timeout = map_smb_error(SmbError::Timeout, ErrorPhase::Read, Duration::from_secs(10));
        assert!(matches!(timeout, ProtocolError::Timeout(d) if d == Duration::from_secs(10)));
        assert!(timeout.is_transient());

        let op_timeout = map_smb_error(
            SmbError::Timeout,
            ErrorPhase::Operation,
            Duration::from_secs(10),
        );
        assert!(matches!(op_timeout, ProtocolError::Timeout(d) if d == Duration::from_secs(10)));
    }
    #[test]
    fn network_name_deleted_is_connection_loss() {
        for phase in [ErrorPhase::Read, ErrorPhase::Operation] {
            let err = map_smb_error(
                protocol(NtStatus::NETWORK_NAME_DELETED, Command::Read),
                phase,
                Duration::from_secs(10),
            );
            assert!(
                matches!(err, ProtocolError::Interrupted(_)),
                "{phase:?}: {err:?}"
            );
        }
        let connect = map_smb_error(
            protocol(NtStatus::NETWORK_NAME_DELETED, Command::TreeConnect),
            ErrorPhase::Connect,
            Duration::from_secs(10),
        );
        assert!(matches!(connect, ProtocolError::Unreachable(_)));
    }

    #[test]
    fn session_expired_user_deleted_and_file_closed_are_connection_loss() {
        for status in [
            NtStatus::NETWORK_SESSION_EXPIRED,
            NtStatus::USER_SESSION_DELETED,
            NtStatus::FILE_CLOSED,
        ] {
            for phase in [ErrorPhase::Read, ErrorPhase::Operation] {
                let err = map_smb_error(
                    protocol(status, Command::Read),
                    phase,
                    Duration::from_secs(10),
                );
                assert!(
                    matches!(err, ProtocolError::Interrupted(_)),
                    "{status:?} {phase:?}: {err:?}"
                );
            }
            let connect = map_smb_error(
                protocol(status, Command::TreeConnect),
                ErrorPhase::Connect,
                Duration::from_secs(10),
            );
            assert!(
                matches!(connect, ProtocolError::Unreachable(_)),
                "{status:?}: {connect:?}"
            );
        }
    }

    #[test]
    fn read_timeout_maps_to_timeout_for_buffer_backoff() {
        let timeout = Duration::from_secs(10);
        let err = map_smb_error(SmbError::Timeout, ErrorPhase::Read, timeout);
        assert!(
            matches!(err, ProtocolError::Timeout(d) if d == timeout),
            "{err:?}"
        );
    }

    #[test]
    fn only_account_statuses_are_unauthorized_at_login() {
        let invalid = map_smb_error(
            protocol(NtStatus::INVALID_PARAMETER, Command::SessionSetup),
            ErrorPhase::Connect,
            Duration::from_secs(10),
        );
        assert!(
            !matches!(invalid, ProtocolError::Unauthorized),
            "INVALID_PARAMETER must not map to Unauthorized: {invalid:?}"
        );
        let logon = map_smb_error(
            protocol(NtStatus::LOGON_FAILURE, Command::SessionSetup),
            ErrorPhase::Connect,
            Duration::from_secs(10),
        );
        assert!(matches!(logon, ProtocolError::Unauthorized));
    }

    #[test]
    fn resource_errors_are_transient_and_delete_pending_is_not_found() {
        for status in [
            NtStatus::INSUFFICIENT_RESOURCES,
            NtStatus::INSUFF_SERVER_RESOURCES,
            NtStatus::REQUEST_NOT_ACCEPTED,
        ] {
            for phase in [ErrorPhase::Connect, ErrorPhase::Operation, ErrorPhase::Read] {
                let err = map_smb_error(
                    protocol(status, Command::SessionSetup),
                    phase,
                    Duration::from_secs(10),
                );
                assert!(
                    matches!(err, ProtocolError::Transient(_)),
                    "{status:?} {phase:?}: {err:?}"
                );
            }
        }
        for phase in [ErrorPhase::Connect, ErrorPhase::Operation, ErrorPhase::Read] {
            let err = map_smb_error(
                protocol(NtStatus::DELETE_PENDING, Command::Create),
                phase,
                Duration::from_secs(10),
            );
            assert!(
                matches!(err, ProtocolError::NotFound(_)),
                "{phase:?}: {err:?}"
            );
        }
    }
}
