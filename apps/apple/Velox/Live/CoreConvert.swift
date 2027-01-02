// The core's records as the types the screens use, and back.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated extension Certificate {
    init(_ value: FfiCertificate) {
        self.init(
            sha256: value.sha256, subject: value.subject,
            notBefore: value.notBefore, notAfter: value.notAfter)
    }
}

nonisolated extension AddressProblem {
    init(_ value: FfiAddressProblem) {
        switch value {
        case .empty: self = .empty
        case .invalidSyntax: self = .invalidSyntax
        case .invalidScheme: self = .invalidScheme
        case .missingHost: self = .missingHost
        case .invalidPort: self = .invalidPort
        case .invalidPath: self = .invalidPath
        case .unsupportedKind: self = .unsupportedKind
        case .invalidCredentials: self = .invalidCredentials
        }
    }
}

nonisolated extension SourceKind {
    init(_ value: FfiSourceKind) {
        switch value {
        case .local: self = .local
        case .smb: self = .smb
        case .webdav: self = .webdav
        case .jellyfin: self = .jellyfin
        case .emby: self = .emby
        case .plex: self = .plex
        }
    }

    var ffi: FfiSourceKind {
        switch self {
        case .local: .local
        case .smb: .smb
        case .webdav: .webdav
        case .jellyfin: .jellyfin
        case .emby: .emby
        case .plex: .plex
        }
    }
}

nonisolated extension SourceState {
    init(_ value: FfiSourceState) {
        switch value {
        case .unknown: self = .unknown
        case .connecting: self = .connecting
        case .online: self = .online
        case .offline: self = .offline
        case .wrongPassword: self = .wrongPassword
        case .certificateUntrusted(let certificate):
            self = .certificateUntrusted(certificate: Certificate(certificate))
        case .certificateChanged(let expected, let presented):
            self = .certificateChanged(expected: expected, presented: Certificate(presented))
        case .keychainUnavailable: self = .keychainUnavailable
        case .notFound: self = .notFound
        }
    }
}

nonisolated extension SourceStatus {
    init(_ value: FfiSourceStatus) {
        self.init(
            sourceId: value.sourceId, state: SourceState(value.state),
            lastConnectedAtEpochSec: value.lastConnectedAtEpochSec)
    }
}

nonisolated extension ScanStatus {
    init(_ value: FfiScanStatus) {
        switch value {
        case .completed: self = .completed
        case .interrupted: self = .interrupted
        case .failed: self = .failed
        }
    }
}

nonisolated extension SourceItem {
    init(_ value: FfiSourceInfo) {
        self.init(
            id: value.id, kind: SourceKind(value.kind), name: value.name,
            displayAddress: value.displayAddress, username: value.username,
            state: SourceState(value.state),
            lastConnectedAtEpochSec: value.lastConnectedAtEpochSec,
            lastScanAtEpochSec: value.lastScanAtEpochSec,
            lastScanResult: value.lastScanResult.map(ScanStatus.init),
            libraryItemCount: value.libraryItemCount, checkOnOpen: value.checkOnOpen)
    }
}

nonisolated extension FolderKind {
    init(_ value: FfiFolderKind) {
        switch value {
        case .auto: self = .auto
        case .movie: self = .movie
        case .show: self = .show
        }
    }

    var ffi: FfiFolderKind {
        switch self {
        case .auto: .auto
        case .movie: .movie
        case .show: .show
        }
    }
}

nonisolated extension FolderOrder {
    var ffi: FfiFolderOrder {
        let field: FfiFolderSortField = switch self.field {
        case .name: .name
        case .modified: .modified
        case .size: .size
        case .duration: .duration
        }
        return FfiFolderOrder(field: field, descending: descending)
    }
}

nonisolated extension FileCategory {
    init(_ value: FfiFileCategory) {
        switch value {
        case .video: self = .video
        case .photo: self = .photo
        case .subtitle: self = .subtitle
        case .other: self = .other
        }
    }
}

nonisolated extension PlayState {
    init(_ value: FfiPlayState) {
        self.init(
            fileId: value.fileId, positionMs: value.positionMs, durationMs: value.durationMs,
            watched: value.watched, lastPlayedAtEpochSec: value.lastPlayedAtEpochSec,
            updatedAtEpochSec: value.updatedAtEpochSec)
    }
}

nonisolated extension FolderEntry {
    init(_ value: FfiFolderEntry) {
        self.init(
            name: value.name, path: value.path, isFolder: value.isFolder,
            category: value.category.map(FileCategory.init), sizeBytes: value.sizeBytes,
            modifiedAtEpochSec: value.modifiedAtEpochSec, hidden: value.hidden,
            inLibrary: value.inLibrary, folderKind: value.folderKind.map(FolderKind.init),
            pinned: value.pinned, fileId: value.fileId, title: value.title,
            movieId: value.movieId, episodeId: value.episodeId,
            progress: value.progress.map(PlayState.init), watched: value.watched,
            durationMs: value.durationMs, badges: [QualityBadge](core: value.badges))
        isDisc = Self.isServerDisc(name: value.name, path: value.path, isFolder: value.isFolder)
    }

    /// Only a media server shows a name that is not the end of the path, so a
    /// local file that happens to be called like a disc stays playable.
    static func isServerDisc(name: String, path: String, isFolder: Bool) -> Bool {
        !isFolder && !path.hasSuffix(name) && serverPathIsDisc(path: path)
    }
}

nonisolated extension ServerFailure {
    init(_ value: FfiServerFailure) {
        switch value {
        case .addressChanged(let address): self = .addressChanged(address: address)
        case .tooOld(let version, let minimum): self = .tooOld(version: version, minimum: minimum)
        case .accountDisabled: self = .accountDisabled
        case .timedOut: self = .timedOut
        case .differentServer: self = .differentServer
        }
    }
}

nonisolated extension RefreshProblem {
    init(_ value: FfiRefreshProblem) {
        switch value {
        case .wrongPassword: self = .wrongPassword
        case .certificateUntrusted: self = .certificateUntrusted
        case .certificateChanged: self = .certificateChanged
        case .offline: self = .offline
        case .temporarilyUnavailable: self = .temporarilyUnavailable
        case .permissionDenied: self = .permissionDenied
        case .notFound: self = .notFound
        case .other: self = .other
        }
    }
}

nonisolated extension FolderSnapshot {
    init(_ value: FfiFolderSnapshot) {
        self.init(
            path: value.path, entries: value.entries.map(FolderEntry.init), complete: value.complete,
            hiddenOtherCount: value.hiddenOtherCount, readAtEpochSec: value.readAtEpochSec,
            readElapsedMs: value.readElapsedMs, stale: value.stale, truncated: value.truncated,
            refreshProblem: value.refreshProblem.map(RefreshProblem.init))
    }
}

nonisolated extension FolderSummary {
    init(_ value: FfiFolderSummary) {
        self.init(
            path: value.path, folderCount: value.folderCount, videoCount: value.videoCount,
            photoCount: value.photoCount, subtitleCount: value.subtitleCount,
            otherCount: value.otherCount, locked: value.locked, lockedAccount: value.lockedAccount,
            over2000: value.over2000, unreadable: value.unreadable)
    }
}

nonisolated extension FolderSuggestions {
    init(_ value: FfiFolderSuggestions) {
        self.init(
            items: value.items.map { item in
                SuggestedFolder(
                    path: item.path, name: item.name, kind: item.kind.map(FolderKind.init),
                    selected: item.selected, isRoot: item.isRoot, locked: item.locked,
                    subfolderCount: item.subfolderCount, videoCount: item.videoCount,
                    photoCount: item.photoCount, countsKnown: item.countsKnown)
            },
            complete: value.complete)
    }
}

nonisolated extension MetadataStatus {
    init(_ value: FfiMetadataStatus) {
        switch value {
        case .ok: self = .ok
        case .offline: self = .offline
        case .notConfigured: self = .notConfigured
        case .keyRejected: self = .keyRejected
        }
    }
}

nonisolated extension ScanFailure {
    init(_ value: FfiScanFailure) {
        switch value {
        case .offline: self = .offline
        case .wrongPassword: self = .wrongPassword
        case .certificate: self = .certificate
        case .keychainUnavailable: self = .keychainUnavailable
        case .notFound: self = .notFound
        case .sourceRemoved: self = .sourceRemoved
        case .storage: self = .storage
        case .other: self = .other
        }
    }
}

nonisolated extension ScanPhase {
    init(_ value: FfiScanPhase) {
        switch value {
        case .queued: self = .queued
        case .listing: self = .listing
        case .identifying(let recognized, let filesDone, let filesTotal, let listingDone):
            self = .identifying(
                recognized: recognized, filesDone: filesDone, filesTotal: filesTotal,
                listingDone: listingDone)
        case .completed(let added, let unmatched, let metadata):
            self = .completed(added: added, unmatched: unmatched, metadata: MetadataStatus(metadata))
        case .failed(let reason): self = .failed(reason: ScanFailure(reason))
        case .cancelled: self = .cancelled
        }
    }
}

nonisolated extension ScanState {
    init(_ value: FfiScanState) {
        self.init(sourceId: value.sourceId, path: value.path, phase: ScanPhase(value.phase))
    }
}

nonisolated extension DraftInfo {
    init(_ value: FfiDraftInfo) {
        self.init(
            canonicalAddress: value.canonicalAddress, unencrypted: value.unencrypted,
            existingSourceId: value.existingSourceId, suggestedName: value.suggestedName,
            username: value.username)
    }
}

nonisolated extension LibraryFolderRule {
    init(_ value: FfiLibraryFolderRule) {
        self.init(path: value.path, included: value.included, kind: FolderKind(value.kind))
    }

    var ffi: FfiLibraryFolderRule {
        FfiLibraryFolderRule(path: path, included: included, kind: kind.ffi)
    }
}

nonisolated extension SourceDraft {
    /// Holds the password: never print or log the result.
    var ffi: FfiSourceDraft {
        FfiSourceDraft(
            kind: kind.ffi, address: address, username: username, password: password,
            domain: domain, trustedCertificate: trustedCertificate)
    }
}

nonisolated extension ConnectionUpdate {
    /// Holds the password: never print or log the result.
    var ffi: FfiConnectionUpdate {
        FfiConnectionUpdate(
            address: address, username: username, password: password,
            clearPassword: clearPassword, domain: domain, trustedCertificate: trustedCertificate)
    }
}
