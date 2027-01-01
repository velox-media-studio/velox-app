// Keeps the app's own folder in the library while there is a video in it: adds
// and removes the source, and has it scanned when its content changed.
#if canImport(Darwin)
import Foundation
@preconcurrency import VeloxCoreBindings

/// What is remembered about the app's folder between launches.
nonisolated struct AppFolderMemory: Codable, Equatable {
    /// The source has been there since the folder last had no video.
    var added = false
    /// The content that was scanned last.
    var scanned: String?

    static func load(_ file: URL) -> AppFolderMemory {
        guard let data = try? Data(contentsOf: file),
              let saved = try? JSONDecoder().decode(AppFolderMemory.self, from: data)
        else { return AppFolderMemory() }
        return saved
    }

    func save(_ file: URL) {
        try? JSONEncoder().encode(self).write(to: file, options: .atomic)
    }
}

final class AppFolderSync {
    private let root: URL
    private let file: URL
    private let services: () async -> CoreServices?
    /// The core reports nothing when a source is removed.
    private let removed: () -> Void
    /// Goes through every file, so it is never called on the main thread.
    private let read: @Sendable (URL) -> FolderStamp?
    private var watcher: FolderWatcher?
    private(set) var settle: FolderSettle?

    init(
        root: URL, file: URL, services: @escaping () async -> CoreServices?,
        read: @escaping @Sendable (URL) -> FolderStamp? = { FolderStamp.read($0) },
        removed: @escaping () -> Void = {}
    ) {
        self.root = root
        self.file = file
        self.services = services
        self.read = read
        self.removed = removed
    }

    /// Matches the source to what is in the folder, then follows the folder.
    func start() async {
        guard settle == nil, let services = await services() else { return }
        // A folder that cannot be read is left as it is. A failure is tried
        // again with the next change or launch.
        if let stamp = await look() { _ = try? await match(stamp, services) }
        let root = root
        let read = read
        let watcher = FolderWatcher(root: root) { [weak self] in
            Task { await self?.check() }
        }
        self.watcher = watcher
        settle = FolderSettle(
            scanned: AppFolderMemory.load(file).scanned,
            read: { read(root) },
            observe: { watcher.watch($0) },
            scan: { [weak self] stamp in await self?.scan(stamp, services) ?? false }
        )
        await check()
    }

    /// Looks again, after a change or when the app comes back.
    func check() async {
        await settle?.changed()
    }

    func stop() async {
        watcher?.stop()
        await settle?.stop()
    }

    /// One look at the folder, away from the main thread.
    private func look() async -> FolderStamp? {
        await Self.background(read, root)
    }

    @concurrent
    private nonisolated static func background(
        _ read: @Sendable (URL) -> FolderStamp?, _ root: URL
    ) async -> FolderStamp? {
        read(root)
    }

    /// Adds or removes the source as the content asks for. Returns the id of a
    /// source that was there already and stays.
    private func match(_ stamp: FolderStamp, _ services: CoreServices) async throws -> UInt64? {
        let source = try await services.sources.list().first { $0.displayAddress == appFolderAddress }
        var memory = AppFolderMemory.load(file)
        let hasVideo = stamp.hasVideo
        var kept: UInt64?
        switch AppFolderRule.step(hasVideo: hasVideo, hasSource: source != nil, added: memory.added) {
        case .add:
            try await add(services)
            // Saving scans.
            memory.scanned = stamp.signature
        case .remove:
            // Watch progress stays in the core for when it is added again.
            if let source {
                try await services.sources.remove(sourceId: source.id)
                removed()
            }
        case .keep:
            kept = source?.id
        }
        memory.added = hasVideo
        memory.save(file)
        return kept
    }

    private func add(_ services: CoreServices) async throws {
        let draft = SourceDraft(kind: .local, address: appFolderAddress)
        let connection = try await services.sources.startConnect(draft: draft.ffi).result()
        guard connection.info().existingSourceId == nil else { return }
        _ = try await connection.save(
            name: "Velox", checkOnOpen: true,
            selections: [FfiFolderSelection(path: "", kind: .auto)])
    }

    private func scan(_ stamp: FolderStamp, _ services: CoreServices) async -> Bool {
        do {
            // Nothing to keep up to date without a source.
            if let id = try await match(stamp, services) {
                // A scan asked for while one runs is dropped, and the running
                // one may be past the new files.
                while services.core.scanStates().contains(where: {
                    $0.sourceId == id && !ScanState($0).phase.isFinal
                }) {
                    try await Task.sleep(for: .seconds(1))
                }
                try services.core.startScan(sourceId: id, path: nil)
            }
        } catch {
            return false
        }
        var memory = AppFolderMemory.load(file)
        memory.scanned = stamp.signature
        memory.save(file)
        return true
    }
}
#endif
