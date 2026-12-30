// The file source screens on top of the Rust core.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated final class CoreSourcesClient: SourcesClient, LocalFolderAdding, LocalFolderRelocating,
    @unchecked Sendable
{
    /// The files of the last "mark watched" and what they were before.
    private struct Mark {
        var sourceId: UInt64
        var paths: Set<String>
        var change: FfiWatchedChange
    }

    private let host: CoreHost
    private let lock = NSLock()
    private var lastMark: Mark?

    init(host: CoreHost) {
        self.host = host
    }

    /// Matching, movie pages and source settings have no screen to open yet.
    var capabilities: SourcesCapabilities {
        SourcesCapabilities(
            pin: true, libraryMembership: true, scan: true, markWatched: true, reconnect: true,
            chooseFolder: true)
    }

    func sources() async throws -> [SourceItem] {
        let services = try await host.openServices()
        return try await coreCall { try await services.sources.list().map(SourceItem.init) }
    }

    func updates() -> AsyncStream<SourcesUpdate> {
        // Subscribe now, so that nothing is missed while the core opens.
        // The core's records are plain values that are not declared Sendable.
        let library = host.events.libraryChanges()
        let states = PlainRecords(stream: host.events.sourceChanges())
        let scans = PlainRecords(stream: host.events.scanChanges())
        let host = host
        return AsyncStream { continuation in
            let task = Task.detached {
                // Scans already under way are not reported again by the core.
                if let services = try? await host.openServices() {
                    for scan in services.core.scanStates() where !scan.phase.isFinal {
                        continuation.yield(.scan(ScanState(scan)))
                    }
                }
                await withTaskGroup(of: Void.self) { group in
                    group.addTask { for await _ in library { continuation.yield(.library) } }
                    group.addTask {
                        for await status in states.stream { continuation.yield(.source(SourceStatus(status))) }
                    }
                    group.addTask {
                        for await scan in scans.stream { continuation.yield(.scan(ScanState(scan))) }
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func openFolder(_ folder: FolderRef, order: FolderOrder, showAll: Bool) -> any FolderListing {
        let host = host
        return CoreFolderListing {
            try await host.openServices().sources.openFolder(
                sourceId: folder.sourceId, path: folder.path, order: order.ffi, showAll: showAll)
        }
    }

    func summarize(source: UInt64, paths: [String]) -> any FolderSummaries {
        let host = host
        return CoreFolderSummaries {
            try await host.openServices().sources.summarize(sourceId: source, paths: paths)
        }
    }

    func reconnect(source: UInt64) async throws {
        let services = try await host.openServices()
        let operation = CoreOperation { cancel in
            try await SourceStatus(services.sources.reconnect(sourceId: source, cancel: cancel))
        }
        if let error = SourceError(state: try await operation.result().state) { throw error }
    }

    func pinnedFolders() async throws -> [FolderRef] {
        let services = try await host.openServices()
        return try await coreCall {
            try await services.library.listPinnedFolders().map {
                FolderRef(sourceId: $0.sourceId, path: $0.path)
            }
        }
    }

    func setPinned(_ pinned: Bool, folder: FolderRef) async throws {
        let services = try await host.openServices()
        try await coreCall {
            if pinned {
                try await services.library.pinFolder(sourceId: folder.sourceId, path: folder.path)
            } else {
                _ = try await services.library.unpinFolder(sourceId: folder.sourceId, path: folder.path)
            }
        }
    }

    /// A folder put into the library is scanned right away.
    func setInLibrary(_ included: Bool, folder: FolderRef) async throws {
        let services = try await host.openServices()
        try await coreCall {
            let rule = try await services.library.effectiveFolderRule(
                sourceId: folder.sourceId, path: folder.path)
            try await services.library.setFolderInLibrary(
                sourceId: folder.sourceId, path: folder.path, included: included, kind: rule.kind)
        }
        if included { try await startScan(folder) }
    }

    func startScan(_ folder: FolderRef) async throws {
        let services = try await host.openServices()
        try await coreCall {
            try services.core.startScan(
                sourceId: folder.sourceId, path: folder.isRoot ? nil : folder.path)
        }
    }

    func cancelScan(source: UInt64) async throws {
        let services = try await host.openServices()
        services.core.cancelScan(sourceId: source)
    }

    /// Moves a local source to a folder picked again, then looks at it and scans it.
    func relocateLocalFolder(source: UInt64, url: URL) async throws {
        let services = try await host.openServices()
        let saved = try await coreCall { try await services.sources.list().first { $0.id == source } }
        guard let saved, saved.kind == .local else { throw SourceError.sourceRemoved }
        do {
            try host.folders.replace(saved.displayAddress, with: url)
        } catch LocalRootReplaceError.inUse {
            throw SourceError.alreadyExists(sourceId: source)
        } catch LocalRootReplaceError.fixed {
            throw SourceError.unsupported
        }
        services.core.cancelScan(sourceId: source)
        let status = try await coreCall { try await services.sources.check(sourceId: source, cancel: nil) }
        if let error = SourceError(state: SourceStatus(status).state) { throw error }
        try await coreCall { try services.core.startScan(sourceId: source, path: nil) }
    }

    /// Marking the same files unwatched right after marking them watched is the
    /// screens' undo: it puts back how far each had been played.
    func setWatched(_ watched: Bool, entries: [FolderEntry], in folder: FolderRef) async throws {
        let paths = entries.filter { !$0.isFolder }.map(\.path)
        guard !paths.isEmpty else { return }
        let services = try await host.openServices()
        let last = lock.withLock {
            defer { lastMark = nil }
            return lastMark
        }
        try await coreCall {
            if !watched, let last, last.sourceId == folder.sourceId, last.paths == Set(paths),
               last.change.previous.allSatisfy({ !Self.isSeen($0.state) }) {
                try await services.library.undoWatchedChange(change: last.change)
                return
            }
            let change = try await services.library.markFilesWatched(
                sourceId: folder.sourceId, paths: paths, watched: watched)
            if watched {
                lock.withLock {
                    lastMark = Mark(sourceId: folder.sourceId, paths: Set(paths), change: change)
                }
            }
        }
    }

    private static func isSeen(_ state: FfiPlayState?) -> Bool {
        guard let state else { return false }
        return state.watched || (state.durationMs > 0 && state.positionMs * 100 >= state.durationMs * 90)
    }

    /// Keeps a picked folder, saves it as a source with all of it in the
    /// library and scans it. The bookmark is taken back when that fails.
    func addLocalFolder(_ url: URL) async throws {
        let services = try await host.openServices()
        let folders = host.folders
        let known = folders.addresses
        let address = try await coreCall { try folders.add(url) }
        do {
            let draft = SourceDraft(kind: .local, address: address)
            try await coreCall {
                let connection = try await services.sources.startConnect(draft: draft.ffi).result()
                if let existing = connection.info().existingSourceId {
                    try services.core.startScan(sourceId: existing, path: nil)
                    return
                }
                _ = try await connection.save(
                    name: url.lastPathComponent, checkOnOpen: true,
                    selections: [FfiFolderSelection(path: "", kind: .auto)])
            }
        } catch {
            let saved = (try? await services.sources.list())?.contains { $0.displayAddress == address }
            if !known.contains(address), saved != true { try? folders.remove(address) }
            throw error
        }
    }
}

/// A stream of the core's records, so that it can be read from another task.
nonisolated private struct PlainRecords<Record>: @unchecked Sendable {
    let stream: AsyncStream<Record>
}
