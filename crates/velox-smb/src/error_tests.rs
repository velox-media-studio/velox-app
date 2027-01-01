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
