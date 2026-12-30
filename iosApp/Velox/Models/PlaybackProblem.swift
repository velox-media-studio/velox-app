// Why a file of a source could not be played, and what can be done about it.
// Foundation only.
import Foundation

nonisolated enum PlaybackProblem: Sendable, Equatable {
    case offline, wrongPassword, permissionDenied, gone, certificate, keychain, other

    /// What a line of the message says instead of its `%@`.
    enum Argument: Sendable, Equatable { case none, sourceName, fileName }

    struct Line: Sendable, Equatable {
        /// A key of `Sources.xcstrings`, without its `s.` prefix.
        var key: String
        var argument: Argument = .none
    }

    /// Nil when the open was only given up, so there is nothing to say.
    init?(_ error: SourceError) {
        switch error {
        case .cancelled: return nil
        case .offline, .temporarilyUnavailable: self = .offline
        case .wrongPassword: self = .wrongPassword
        case .permissionDenied: self = .permissionDenied
        case .notFound, .sourceRemoved: self = .gone
        case .certificateChanged, .certificateUntrusted: self = .certificate
        case .keychainLocked, .keychainUnavailable: self = .keychain
        case .shareListingDenied, .notAServer, .unsupported, .invalidAddress, .alreadyExists,
             .storage, .closed, .other:
            self = .other
        }
    }

    /// A file that is gone does not come back by asking again.
    var canRetry: Bool { self != .gone }

    var title: Line {
        switch self {
        case .offline: Line(key: "play.offline", argument: .sourceName)
        case .wrongPassword: Line(key: "msg.password", argument: .sourceName)
        case .permissionDenied: Line(key: "play.denied")
        case .gone: Line(key: "play.gone")
        case .certificate: Line(key: "msg.certificate", argument: .sourceName)
        case .keychain: Line(key: "state.keychain")
        case .other: Line(key: "play.other")
        }
    }

    var text: Line {
        switch self {
        case .offline: Line(key: "play.offline.text")
        case .wrongPassword: Line(key: "play.password.text")
        case .permissionDenied: Line(key: "msg.denied.textNoAccount", argument: .fileName)
        case .gone: Line(key: "msg.gone.text")
        case .certificate: Line(key: "play.certificate.text")
        case .keychain: Line(key: "play.keychain.text")
        case .other: Line(key: "msg.other.text")
        }
    }
}
