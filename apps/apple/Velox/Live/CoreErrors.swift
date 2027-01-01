// Every error of the core as a `SourceError`. No switch here has a default:
// a case added in Rust has to stop the build until it is mapped.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated extension SourceError {
    init(_ error: FfiSourceError) {
        switch error {
        case .Offline: self = .offline
        case .TemporarilyUnavailable: self = .temporarilyUnavailable
        case .WrongPassword: self = .wrongPassword
        case .PermissionDenied(let account): self = .permissionDenied(account: account)
        case .NotFound: self = .notFound
        case .CertificateUntrusted(let certificate):
            self = .certificateUntrusted(certificate: Certificate(certificate))
        case .CertificateChanged(let expected, let presented):
            self = .certificateChanged(expected: expected, presented: Certificate(presented))
        case .ShareListingDenied: self = .shareListingDenied
        case .NotAServer: self = .notAServer
        case .Unsupported: self = .unsupported
        case .KeychainLocked: self = .keychainLocked
        case .KeychainUnavailable: self = .keychainUnavailable
        case .InvalidAddress(let problem): self = .invalidAddress(problem: AddressProblem(problem))
        case .AlreadyExists(let sourceId): self = .alreadyExists(sourceId: sourceId)
        case .SourceRemoved: self = .sourceRemoved
        case .Cancelled: self = .cancelled
        case .Storage: self = .storage
        case .Closed: self = .closed
        case .Other: self = .other
        }
    }

    init(_ error: FfiLibraryError) {
        switch error {
        case .NotFound: self = .notFound
        case .InvalidArgument: self = .other
        case .Busy: self = .temporarilyUnavailable
        case .Storage: self = .storage
        case .Superseded: self = .cancelled
        }
    }

    init(_ error: FfiLocalRootError) {
        switch error {
        case .NotFound: self = .notFound
        case .PermissionDenied: self = .permissionDenied(account: nil)
        case .Failed: self = .other
        }
    }

    static func from(_ error: any Error) -> SourceError {
        switch error {
        case let error as SourceError: error
        case let error as FfiSourceError: SourceError(error)
        case let error as FfiLibraryError: SourceError(error)
        case let error as FfiLocalRootError: SourceError(error)
        case is CancellationError: .cancelled
        default: .other
        }
    }

    /// Why a source in this state cannot be used; nil when nothing is wrong.
    init?(state: SourceState) {
        switch state {
        case .unknown, .connecting, .online: return nil
        case .offline: self = .offline
        case .wrongPassword: self = .wrongPassword
        case .certificateUntrusted(let certificate): self = .certificateUntrusted(certificate: certificate)
        case .certificateChanged(let expected, let presented):
            self = .certificateChanged(expected: expected, presented: presented)
        case .keychainUnavailable: self = .keychainUnavailable
        case .notFound: self = .notFound
        }
    }
}

/// Runs a call into the core and turns what it throws into a `SourceError`.
nonisolated func coreCall<T>(_ work: () async throws -> T) async throws -> T {
    do {
        return try await work()
    } catch {
        throw SourceError.from(error)
    }
}

extension CoreHost {
    /// The open core, or why there is none.
    func openServices() async throws -> CoreServices {
        if let services = await services() { return services }
        if case .failed(.storage) = state { throw SourceError.storage }
        throw SourceError.closed
    }
}
