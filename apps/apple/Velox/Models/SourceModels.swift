// What the file source screens know about sources and folders. The screens get
// all data through `SourcesClient`.
//
// The data types mirror the Rust core's FFI records one to one. This file uses
// Foundation only, so it builds and tests on Linux too.
import Foundation

// MARK: - Sources

nonisolated enum SourceKind: String, Sendable, Hashable, CaseIterable {
    case local, smb, webdav, jellyfin, emby, plex
}

/// Certificate details shown before the user decides to trust a server.
nonisolated struct Certificate: Sendable, Hashable {
    var sha256: String
    var subject: String
    var notBefore: String
    var notAfter: String
}

/// Connection state of a source.
nonisolated enum SourceState: Sendable, Hashable {
    /// Not contacted since the core was opened.
    case unknown
    case connecting
    case online
    case offline
    case wrongPassword
    case certificateUntrusted(certificate: Certificate)
    case certificateChanged(expected: [String], presented: Certificate)
    case keychainUnavailable
    /// The server is reachable but the folder is gone.
    case notFound
}

nonisolated enum ScanStatus: Sendable, Hashable {
    case completed, interrupted, failed
}

/// A saved source. Passwords are never included.
nonisolated struct SourceItem: Sendable, Hashable, Identifiable {
    var id: UInt64
    var kind: SourceKind
    var name: String
    /// Canonical address. For local sources this is the app's opaque address.
    var displayAddress: String
    var username: String? = nil
    var state: SourceState
    var lastConnectedAtEpochSec: Int64? = nil
    var lastScanAtEpochSec: Int64? = nil
    var lastScanResult: ScanStatus? = nil
    /// Movies and shows from this source in the library.
    var libraryItemCount: UInt64 = 0
    /// Scan for new media each time the source comes online.
    var checkOnOpen: Bool = false
}

/// A source's connection state.
nonisolated struct SourceStatus: Sendable, Hashable {
    var sourceId: UInt64
    var state: SourceState
    var lastConnectedAtEpochSec: Int64? = nil
}

// MARK: - Folders

/// A folder of a source. `path` is relative to the source; empty for its root.
nonisolated struct FolderRef: Sendable, Hashable, Codable {
    var sourceId: UInt64
    var path: String

    init(sourceId: UInt64, path: String = "") {
        self.sourceId = sourceId
        self.path = path
    }

    var isRoot: Bool { path.isEmpty }
    var components: [String] { path.split(separator: "/").map(String.init) }
    var name: String { components.last ?? "" }
    var parent: FolderRef? {
        guard !isRoot else { return nil }
        return FolderRef(sourceId: sourceId, path: components.dropLast().joined(separator: "/"))
    }

    func appending(_ name: String) -> FolderRef {
        FolderRef(sourceId: sourceId, path: isRoot ? name : path + "/" + name)
    }
}

nonisolated enum FolderSortField: String, Sendable, Hashable, Codable {
    case name, modified, size, duration
}

/// Sort order of a folder listing. Folders always come first.
nonisolated struct FolderOrder: Sendable, Hashable, Codable {
    var field: FolderSortField = .name
    var descending: Bool = false
}

nonisolated enum FileCategory: Sendable, Hashable {
    case video, photo, subtitle, other
}

nonisolated enum FolderKind: Sendable, Hashable {
    case auto, movie, show
}

nonisolated struct PlayState: Sendable, Hashable {
    var fileId: UInt64
    var positionMs: UInt64
    var durationMs: UInt64
    var watched: Bool
    var lastPlayedAtEpochSec: Int64? = nil
    var updatedAtEpochSec: Int64 = 0
}

/// Picture shown for an entry. Not part of the FFI record.
nonisolated enum FolderThumbnail: Sendable, Hashable {
    /// An image in the app's asset catalogs. `focusX` (0...1) picks the part of
    /// the picture that stays visible when `zoom` is above 1.
    case asset(name: String, focusX: Double = 0.5, zoom: Double = 1)
    /// An image file on disk.
    case file(URL)
}

/// One row of a folder listing.
nonisolated struct FolderEntry: Sendable, Hashable, Identifiable {
    var name: String
    var path: String
    var isFolder: Bool
    /// `nil` for folders.
    var category: FileCategory? = nil
    var sizeBytes: UInt64? = nil
    var modifiedAtEpochSec: Int64? = nil
    var hidden: Bool = false
    /// Folders only: whether scans include it.
    var inLibrary: Bool? = nil
    var folderKind: FolderKind? = nil
    var pinned: Bool = false
    var fileId: UInt64? = nil
    var title: String? = nil
    var movieId: UInt64? = nil
    var episodeId: UInt64? = nil
    var progress: PlayState? = nil
    var watched: Bool = false
    /// A disc image or disc folder of a media server, which cannot be played.
    var isDisc: Bool = false
    var durationMs: UInt64? = nil
    var thumbnail: FolderThumbnail? = nil
    var badges: [QualityBadge] = []

    var id: String { path }
}

/// Why a listing shows older, cached content.
nonisolated enum RefreshProblem: Sendable, Hashable {
    case wrongPassword
    case certificateUntrusted
    case certificateChanged
    case offline
    case temporarilyUnavailable
    case permissionDenied
    case notFound
    case other
}

/// A complete listing; each one replaces the previous.
nonisolated struct FolderSnapshot: Sendable, Hashable {
    var path: String
    var entries: [FolderEntry]
    /// False while the folder is still being read.
    var complete: Bool
    /// Files left out because they are not videos.
    var hiddenOtherCount: UInt64 = 0
    var readAtEpochSec: Int64 = 0
    var readElapsedMs: UInt64 = 0
    /// The entries come from the offline cache.
    var stale: Bool = false
    /// The folder has more entries than one listing carries.
    var truncated: Bool = false
    var refreshProblem: RefreshProblem? = nil
}

/// Counts for the caption under a folder.
nonisolated struct FolderSummary: Sendable, Hashable {
    var path: String
    var folderCount: UInt64 = 0
    var videoCount: UInt64 = 0
    var photoCount: UInt64 = 0
    var subtitleCount: UInt64 = 0
    var otherCount: UInt64 = 0
    /// The account may not read this folder.
    var locked: Bool = false
    var lockedAccount: String? = nil
    /// Show "2000+": counting stopped there.
    var over2000: Bool = false
    var unreadable: Bool = false
}

// MARK: - Scans

nonisolated enum MetadataStatus: Sendable, Hashable {
    case ok, offline
    /// No key is set; only file names and NFO files were used.
    case notConfigured
    case keyRejected
}

/// Why a scan failed.
nonisolated enum ScanFailure: Sendable, Hashable {
    case offline
    case wrongPassword
    /// The server's certificate needs confirmation.
    case certificate
    case keychainUnavailable
    case notFound
    case sourceRemoved
    case storage
    case other
}

nonisolated enum ScanPhase: Sendable, Hashable {
    case queued
    /// Reading folders; nothing recognized yet.
    case listing
    /// `filesTotal` grows until `listingDone`.
    case identifying(recognized: UInt64, filesDone: UInt64, filesTotal: UInt64, listingDone: Bool)
    case completed(added: UInt64, unmatched: UInt64, metadata: MetadataStatus)
    case failed(reason: ScanFailure)
    case cancelled

    var isFinal: Bool {
        switch self {
        case .completed, .failed, .cancelled: true
        case .queued, .listing, .identifying: false
        }
    }
}

nonisolated struct ScanState: Sendable, Hashable {
    var sourceId: UInt64
    var path: String? = nil
    var phase: ScanPhase
}

// MARK: - Errors

nonisolated enum AddressProblem: Sendable, Hashable {
    case empty
    case invalidSyntax
    case invalidScheme
    case missingHost
    case invalidPort
    case invalidPath
    case unsupportedKind
    case invalidCredentials
}

/// One case per reason a source operation can fail.
nonisolated enum SourceError: Error, Sendable, Hashable {
    case offline
    case temporarilyUnavailable
    case wrongPassword
    case permissionDenied(account: String?)
    case notFound
    case certificateUntrusted(certificate: Certificate)
    case certificateChanged(expected: [String], presented: Certificate)
    case shareListingDenied
    case notAServer
    case unsupported
    case keychainLocked
    case keychainUnavailable
    case invalidAddress(problem: AddressProblem)
    case alreadyExists(sourceId: UInt64)
    case sourceRemoved
    case cancelled
    case storage
    case closed
    case other
}

// MARK: - Client

/// What the client can do. The screens leave out anything that is `false`.
nonisolated struct SourcesCapabilities: Sendable, Hashable {
    /// `setPinned`.
    var pin: Bool = false
    /// `setInLibrary`.
    var libraryMembership: Bool = false
    /// `startScan`.
    var scan: Bool = false
    /// `setWatched`.
    var markWatched: Bool = false
    /// `reconnect`.
    var reconnect: Bool = false
    /// Picking another local folder; the client also has to be a
    /// `LocalFolderAdding`.
    var chooseFolder: Bool = false
    /// Manual matching. Needs a screen to open.
    var rematch: Bool = false
    /// Opening the movie or show page of an entry.
    var moviePage: Bool = false
    /// Changing a source's address or login. Needs a screen to open.
    var sourceSettings: Bool = false
}

nonisolated enum SourcesUpdate: Sendable, Hashable {
    case source(SourceStatus)
    case scan(ScanState)
    case library
}

/// One reading of a folder. Every snapshot is a whole list.
///
/// 1. Read within 300 ms: one snapshot, `complete` and not `stale`.
/// 2. Slow, seen before: first the previous content, `complete`, `stale` and
///    without `refreshProblem` ("old content while the new is being read"),
///    then a fresh one.
/// 3. Slow, never seen: unfinished snapshots, the first possibly empty, each
///    fuller than the last; the final one is `complete`.
/// 4. Unreachable, seen before: a `stale` snapshot with `refreshProblem`. One
///    without it may have come first.
/// 5. Unreachable, never seen: `next()` throws.
/// 6. Folder gone: `next()` throws `notFound`, even after old content.
///
/// Only `nil` from `next()` means the reading is over; `complete` does not.
nonisolated protocol FolderListing: Sendable {
    /// The next complete snapshot, or `nil` when there are no more.
    func next() async throws -> FolderSnapshot?
    func cancel()
}

nonisolated protocol FolderSummaries: Sendable {
    /// The counts of one more folder, or `nil` when there are no more.
    func next() async throws -> FolderSummary?
    func cancel()
}

nonisolated protocol SourcesClient: Sendable {
    var capabilities: SourcesCapabilities { get }
    func sources() async throws -> [SourceItem]
    func updates() -> AsyncStream<SourcesUpdate>
    func openFolder(_ folder: FolderRef, order: FolderOrder, showAll: Bool) -> any FolderListing
    func summarize(source: UInt64, paths: [String]) -> any FolderSummaries
    func reconnect(source: UInt64) async throws
    func pinnedFolders() async throws -> [FolderRef]
    func setPinned(_ pinned: Bool, folder: FolderRef) async throws
    func setInLibrary(_ included: Bool, folder: FolderRef) async throws
    func startScan(_ folder: FolderRef) async throws
    /// Stops the scan of a source; nothing happens when none is running.
    func cancelScan(source: UInt64) async throws
    func setWatched(_ watched: Bool, entries: [FolderEntry], in folder: FolderRef) async throws
}

/// A client that can keep a folder the user picked in the system's file panel.
nonisolated protocol LocalFolderAdding: Sendable {
    func addLocalFolder(_ url: URL) async throws
}

/// A client that can point a local source at a folder picked again.
nonisolated protocol LocalFolderRelocating: Sendable {
    func relocateLocalFolder(source: UInt64, url: URL) async throws
}

// MARK: - Empty client

private nonisolated struct EmptyListing: FolderListing {
    func next() async throws -> FolderSnapshot? { throw SourceError.sourceRemoved }
    func cancel() {}
}

private nonisolated struct EmptySummaries: FolderSummaries {
    func next() async throws -> FolderSummary? { nil }
    func cancel() {}
}

/// No sources and nothing to do. Used until the core is connected.
nonisolated struct EmptySourcesClient: SourcesClient {
    var capabilities: SourcesCapabilities { SourcesCapabilities() }
    func sources() async throws -> [SourceItem] { [] }
    func updates() -> AsyncStream<SourcesUpdate> { AsyncStream { $0.finish() } }
    func openFolder(_ folder: FolderRef, order: FolderOrder, showAll: Bool) -> any FolderListing { EmptyListing() }
    func summarize(source: UInt64, paths: [String]) -> any FolderSummaries { EmptySummaries() }
    func reconnect(source: UInt64) async throws { throw SourceError.unsupported }
    func pinnedFolders() async throws -> [FolderRef] { [] }
    func setPinned(_ pinned: Bool, folder: FolderRef) async throws { throw SourceError.unsupported }
    func setInLibrary(_ included: Bool, folder: FolderRef) async throws { throw SourceError.unsupported }
    func startScan(_ folder: FolderRef) async throws { throw SourceError.unsupported }
    func cancelScan(source: UInt64) async throws { throw SourceError.unsupported }
    func setWatched(_ watched: Bool, entries: [FolderEntry], in folder: FolderRef) async throws {
        throw SourceError.unsupported
    }
}
