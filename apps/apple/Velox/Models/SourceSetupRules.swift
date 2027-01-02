// The rules of adding a source that need no state: what is sent to the client,
// which folders a selection covers, and how an error reads. Foundation only.
import Foundation

nonisolated enum SourceSetupRules {
    static let shareKinds: [SourceKind] = [.smb, .webdav]
    static let serverKinds: [SourceKind] = [.jellyfin, .emby]
    /// The kinds the form can add.
    static let networkKinds = shareKinds + serverKinds

    static func trimmed(_ text: String) -> String {
        text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Plain http sends the password as it is.
    static func isUnencrypted(kind: SourceKind, address: String) -> Bool {
        (kind == .webdav || kind.isMediaServer) && trimmed(address).lowercased().hasPrefix("http://")
    }

    /// Splits "domain\name" for SMB. Anything else stays a user name.
    static func login(kind: SourceKind, username: String) -> (domain: String?, username: String?) {
        let name = trimmed(username)
        guard !name.isEmpty else { return (nil, nil) }
        guard kind == .smb, let slash = name.firstIndex(of: "\\") else { return (nil, name) }
        let domain = String(name[..<slash])
        let user = String(name[name.index(after: slash)...])
        guard !user.isEmpty else { return (nil, name) }
        return (domain.isEmpty ? nil : domain, user)
    }

    static func draft(
        kind: SourceKind, address: String, username: String, password: String, trustedCertificate: String? = nil
    ) -> SourceDraft {
        let login = login(kind: kind, username: username)
        return SourceDraft(
            kind: kind, address: trimmed(address), username: login.username,
            password: password.isEmpty ? nil : password, domain: login.domain,
            trustedCertificate: trustedCertificate
        )
    }

    /// The host of an address such as "https://user@nas.example:8443/dav".
    static func host(of address: String) -> String {
        var rest = Substring(trimmed(address))
        if let scheme = rest.range(of: "://") { rest = rest[scheme.upperBound...] }
        while rest.first == "/" || rest.first == "\\" { rest = rest.dropFirst() }
        rest = rest.prefix { $0 != "/" && $0 != "\\" }
        if let at = rest.lastIndex(of: "@") { rest = rest[rest.index(after: at)...] }
        if rest.first == "[", let close = rest.firstIndex(of: "]") {
            return String(rest[rest.index(after: rest.startIndex)..<close])
        }
        // More than one colon without brackets is a bare IPv6 address.
        if rest.filter({ $0 == ":" }).count == 1 { rest = rest.prefix { $0 != ":" } }
        return String(rest)
    }

    /// "AB12 CD34 …": groups that are easy to compare by eye.
    static func grouped(fingerprint: String) -> String {
        let digits = Array(fingerprint.uppercased().filter(\.isHexDigit))
        return stride(from: 0, to: digits.count, by: 4)
            .map { String(digits[$0..<min($0 + 4, digits.count)]) }
            .joined(separator: " ")
    }
}

// MARK: - Folder selection

/// The folders picked for the library. A picked folder covers everything under
/// it, so the set never holds a folder together with one of its parents.
nonisolated struct FolderPicks: Sendable, Hashable {
    private(set) var paths: Set<String> = []

    static func isParent(_ parent: String, of path: String) -> Bool {
        guard parent != path else { return false }
        return parent.isEmpty || path.hasPrefix(parent + "/")
    }

    /// The picked folder above this one, if any.
    func covering(_ path: String) -> String? {
        paths.first { Self.isParent($0, of: path) }
    }

    func contains(_ path: String) -> Bool { paths.contains(path) }

    /// Picked itself or through a folder above it.
    func includes(_ path: String) -> Bool { contains(path) || covering(path) != nil }

    /// Picking a folder drops the picks under it. A covered folder cannot be
    /// picked or dropped on its own.
    mutating func set(_ path: String, picked: Bool) {
        guard covering(path) == nil else { return }
        if picked {
            paths = paths.filter { !Self.isParent(path, of: $0) }
            paths.insert(path)
        } else {
            paths.remove(path)
        }
    }
}

// MARK: - Problems

nonisolated enum SetupField: Sendable, Hashable {
    case address, username, password
    /// No field fits; shown above the button.
    case general
}

/// Why connecting or saving did not work.
nonisolated enum SetupProblem: Sendable, Hashable {
    case unreachable(address: String)
    /// The address is on the local network and the app may not use it.
    case noLocalNetwork
    case wrongPassword
    case notAServer(SourceKind)
    case invalidAddress(SourceKind)
    case permissionDenied
    case folderNotFound
    case shareListingDenied
    case alreadyAdded(sourceId: UInt64)
    case keychain
    case storage
    case connectFailed
    case saveFailed
    case tooOld(version: String, minimum: String)
    case accountDisabled
    case addressChanged(address: String)
    case timedOut
    case differentServer

    var field: SetupField {
        switch self {
        case .unreachable, .notAServer, .invalidAddress, .folderNotFound, .shareListingDenied, .alreadyAdded,
             .tooOld, .addressChanged, .timedOut, .differentServer:
            .address
        case .wrongPassword: .password
        case .permissionDenied, .accountDisabled, .noLocalNetwork, .keychain, .storage, .connectFailed, .saveFailed: .general
        }
    }

    /// `nil` when there is nothing to say (the user cancelled).
    static func connecting(_ error: any Error, draft: SourceDraft, failure: ServerFailure? = nil) -> SetupProblem? {
        if error is CancellationError { return nil }
        if error as? SourceError == .cancelled { return nil }
        switch failure {
        case .tooOld(let version, let minimum): return .tooOld(version: version, minimum: minimum)
        case .accountDisabled: return .accountDisabled
        case .addressChanged(let address): return .addressChanged(address: address)
        case .timedOut: return .timedOut
        case .differentServer: return .differentServer
        case nil: break
        }
        switch error as? SourceError {
        case .cancelled: return nil
        case .offline, .temporarilyUnavailable: return .unreachable(address: draft.address)
        case .wrongPassword: return .wrongPassword
        case .notAServer: return .notAServer(draft.kind)
        case .invalidAddress: return .invalidAddress(draft.kind)
        case .permissionDenied: return .permissionDenied
        case .notFound: return .folderNotFound
        case .shareListingDenied: return .shareListingDenied
        case .alreadyExists(let id): return .alreadyAdded(sourceId: id)
        case .keychainLocked, .keychainUnavailable: return .keychain
        default: return .connectFailed
        }
    }

    static func saving(_ error: any Error) -> SetupProblem? {
        if error is CancellationError { return nil }
        switch error as? SourceError {
        case .cancelled: return nil
        case .keychainLocked, .keychainUnavailable: return .keychain
        case .storage: return .storage
        case .alreadyExists(let id): return .alreadyAdded(sourceId: id)
        default: return .saveFailed
        }
    }
}
