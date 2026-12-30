// Keeps the app's own folder in the library: adds it as a source once, and has
// it scanned when its content changed.
#if canImport(Darwin)
import Foundation
import Observation
@preconcurrency import VeloxCoreBindings

/// What is remembered about the app's folder between launches.
nonisolated struct AppFolderMemory: Codable, Equatable {
    /// The source was added. After that only the user adds or removes it.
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

@Observable
final class AppFolderSync {
    /// `nil` until the folder was looked at.
    private(set) var hasContent: Bool?

    @ObservationIgnored private let root: URL
    @ObservationIgnored private let file: URL
    @ObservationIgnored private let services: () async -> CoreServices?
    /// Goes through every file, so it is never called on the main thread.
    @ObservationIgnored private let read: @Sendable (URL) -> FolderStamp?
    @ObservationIgnored private var watcher: FolderWatcher?
    @ObservationIgnored private(set) var settle: FolderSettle?

    init(
        root: URL, file: URL, services: @escaping () async -> CoreServices?,
        read: @escaping @Sendable (URL) -> FolderStamp? = { FolderStamp.read($0) }
    ) {
        self.root = root
        self.file = file
        self.services = services
        self.read = read
    }

    /// Adds the source if that was never done, then follows the folder.
    func start() async {
        guard settle == nil, let services = await services() else { return }
        hasContent = await look().map { !$0.isEmpty }
        await addOnce(services)
        let root = root
        let read = read
        let watcher = FolderWatcher(root: root) { [weak self] in
            Task { await self?.check() }
        }
        self.watcher = watcher
        settle = FolderSettle(
            scanned: AppFolderMemory.load(file).scanned,
            read: { read(root) },
            observe: { [weak self] stamp in
                watcher.watch(stamp)
                await self?.looked(stamp)
            },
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

    private func looked(_ stamp: FolderStamp) {
        let content = !stamp.isEmpty
        if hasContent != content { hasContent = content }
    }

    private func addOnce(_ services: CoreServices) async {
        var memory = AppFolderMemory.load(file)
        guard !memory.added else { return }
        // Before saving, which scans: what comes afterwards is still new.
        let stamp = await look()
        do {
            let draft = SourceDraft(kind: .local, address: appFolderAddress)
            let connection = try await services.sources.startConnect(draft: draft.ffi).result()
            if connection.info().existingSourceId == nil {
                _ = try await connection.save(
                    name: "Velox", checkOnOpen: true,
                    selections: [FfiFolderSelection(path: "", kind: .auto)])
                memory.scanned = stamp?.signature
            }
            memory.added = true
            memory.save(file)
        } catch {
            // Tried again with the next launch.
        }
    }

    private func scan(_ stamp: FolderStamp, _ services: CoreServices) async -> Bool {
        do {
            let sources = try await services.sources.list()
            // Removed by the user: nothing to keep up to date.
            if let source = sources.first(where: { $0.displayAddress == appFolderAddress }) {
                // A scan asked for while one runs is dropped, and the running
                // one may be past the new files.
                while services.core.scanStates().contains(where: {
                    $0.sourceId == source.id && !ScanState($0).phase.isFinal
                }) {
                    try await Task.sleep(for: .seconds(1))
                }
                try services.core.startScan(sourceId: source.id, path: nil)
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
