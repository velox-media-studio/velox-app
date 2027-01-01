// What adding and managing a source needs from a client. The screens get all of
// it through `SourceSetupClient`.
//
// The data types mirror the Rust core's FFI records one to one (without the
// `Ffi` prefix). This file uses Foundation only, so it builds and tests on
// Linux too.
import Foundation

// MARK: - Adding

/// What the user typed when adding a source.
nonisolated struct SourceDraft: Sendable, Hashable, CustomStringConvertible, CustomDebugStringConvertible {
    /// Local, WebDAV or SMB.
    var kind: SourceKind
    var address: String
    var username: String? = nil
    var password: String? = nil
    /// SMB domain or workgroup.
    var domain: String? = nil
    /// SHA-256 of a certificate the user has just confirmed.
    var trustedCertificate: String? = nil

    /// Never prints the password.
    var description: String { "SourceDraft(\(kind.rawValue))" }
    var debugDescription: String { description }
}

/// What a successful connection found, before anything is saved.
nonisolated struct DraftInfo: Sendable, Hashable {
    var canonicalAddress: String
    /// The connection is not encrypted.
    var unencrypted: Bool = false
    /// Set when this address is already saved.
    var existingSourceId: UInt64? = nil
    var suggestedName: String? = nil
    var username: String? = nil
    /// Set when the server turned out to be of this kind.
    var kind: SourceKind? = nil
}

/// A folder picked for the library while adding a source.
nonisolated struct FolderSelection: Sendable, Hashable {
    /// Path relative to the source; empty for the whole source.
    var path: String
    var kind: FolderKind
}

/// A folder suggested for the library.
nonisolated struct SuggestedFolder: Sendable, Hashable {
    var path: String
    var name: String
    var kind: FolderKind? = nil
    /// Preselect this folder.
    var selected: Bool = false
    var isRoot: Bool = false
    var locked: Bool = false
    var subfolderCount: UInt64 = 0
    var videoCount: UInt64 = 0
    var photoCount: UInt64 = 0
    /// False when the counts are unknown rather than zero.
    var countsKnown: Bool = true
}

nonisolated struct FolderSuggestions: Sendable, Hashable {
    var items: [SuggestedFolder]
    /// False when the time budget ran out.
    var complete: Bool = true
}

// MARK: - Settings

/// Changes to a saved source's address or login. `nil` leaves a value alone.
nonisolated struct ConnectionUpdate: Sendable, Hashable, CustomStringConvertible, CustomDebugStringConvertible {
    var address: String? = nil
    var username: String? = nil
    var password: String? = nil
    /// Forget the stored password.
    var clearPassword: Bool = false
    var domain: String? = nil
    var trustedCertificate: String? = nil

    var description: String { "ConnectionUpdate" }
    var debugDescription: String { description }
}

/// Folder inclusion rule of a source.
nonisolated struct LibraryFolderRule: Sendable, Hashable {
    var path: String
    var included: Bool
    var kind: FolderKind
}

// MARK: - Nearby

/// A server found on the local network.
nonisolated struct NearbyServer: Sendable, Hashable, Identifiable {
    var id: String
    var name: String
    var address: String
    var kind: SourceKind
    /// Short description; empty to show the usual one for the kind.
    var note: String = ""
}

// MARK: - Operations

/// Work that can be stopped. Cancelling a Swift task does not stop the core,
/// so callers have to call `cancel()`.
nonisolated protocol SetupOperation<Value>: Sendable {
    associatedtype Value: Sendable
    /// Waits for the answer. After `cancel()` it throws `SourceError.cancelled`.
    func result() async throws -> Value
    func cancel()
}

/// A connection in progress.
nonisolated protocol ConnectAttempt: Sendable {
    /// Waits for the connection. May be called again for the same answer.
    func result() async throws -> any DraftConnection
    /// Why a media server connection failed, asked after `result` has thrown.
    func serverFailure() async -> ServerFailure?
    /// Stops the attempt; `result` then throws `SourceError.cancelled`.
    func cancel()
}

/// A working connection that is not saved yet. Releasing it leaves nothing
/// behind.
nonisolated protocol DraftConnection: Sendable {
    var info: DraftInfo { get }
    func openFolder(_ path: String, order: FolderOrder, showAll: Bool) -> any FolderListing
    func summarize(_ paths: [String]) -> any FolderSummaries
    func suggestFolders() -> any SetupOperation<FolderSuggestions>
    /// Saves the source. When folders are selected their scan starts at once.
    /// Cannot be cancelled.
    func save(name: String, checkOnOpen: Bool, selections: [FolderSelection]) async throws -> SourceItem
}

// MARK: - Client

extension ConnectAttempt {
    nonisolated func serverFailure() async -> ServerFailure? { nil }
}

extension SourceSetupClient {
    nonisolated func serverFailure(source: UInt64) async -> ServerFailure? { nil }
    nonisolated func editFailure(source: UInt64) async -> ServerFailure? { nil }
    nonisolated func setDeviceName(_ name: String) async {}
    nonisolated func localNetworkDenied() async -> Bool { false }
}

nonisolated protocol SourceSetupClient: Sendable {
    func startConnect(_ draft: SourceDraft) -> any ConnectAttempt
    /// Servers on the local network. Each value replaces the one before; ending
    /// the iteration stops the search.
    func nearbyServers() -> AsyncStream<NearbyUpdate>
    /// Looks up a server listed without an address again, without waiting.
    func resolveNearbyNow(_ id: NearbyServer.ID)
    /// Whether the system keeps the app off the local network.
    func localNetworkDenied() async -> Bool

    /// What media servers list this device as.
    func setDeviceName(_ name: String) async

    // Used by the settings page.

    /// Why a saved media server could not be used.
    func serverFailure(source: UInt64) async -> ServerFailure?
    /// Why the last `updateConnection` of a source failed. Says nothing about
    /// the saved source.
    func editFailure(source: UInt64) async -> ServerFailure?

    func rename(source: UInt64, name: String) async throws
    /// Verifies and then saves a new address or login. Cancelling while it
    /// connects changes nothing; cancelling later may still save.
    func updateConnection(source: UInt64, update: ConnectionUpdate) -> any SetupOperation<Void>
    /// Records the certificate the user confirmed.
    func trustCertificate(source: UInt64, sha256: String) async throws
    func setCheckOnOpen(source: UInt64, checkOnOpen: Bool) async throws
    /// Removes the source and its password.
    func remove(source: UInt64) async throws
    func libraryFolders(source: UInt64) async throws -> [LibraryFolderRule]
    func setLibraryFolders(source: UInt64, rules: [LibraryFolderRule]) async throws
    func suggestFolders(source: UInt64) -> any SetupOperation<FolderSuggestions>
}

nonisolated extension SourceSetupClient {
    /// Clients whose list never lacks an address have nothing to do.
    func resolveNearbyNow(_ id: NearbyServer.ID) {}
}
