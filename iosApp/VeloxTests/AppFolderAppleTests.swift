// The app's folder with real files, the system's file events and the real core.
#if os(macOS)
import AppKit
#endif
import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

private nonisolated final class Count: @unchecked Sendable {
    private let lock = NSLock()
    private var scans: [[String]] = []
    private var reads = 0
    private var readsOnMain = 0
    var all: [[String]] { lock.withLock { scans } }
    var readCount: Int { lock.withLock { reads } }
    var mainThreadReads: Int { lock.withLock { readsOnMain } }
    func scanned(_ stamp: FolderStamp) { lock.withLock { scans.append(stamp.items.keys.sorted()) } }
    func read() {
        let main = Thread.isMainThread
        lock.withLock {
            reads += 1
            if main { readsOnMain += 1 }
        }
    }
}

private nonisolated func temporaryFolder() throws -> URL {
    let root = FileManager.default.temporaryDirectory
        .appendingPathComponent("velox-folder-" + UUID().uuidString, isDirectory: true)
        .resolvingSymlinksInPath()
    try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    return root
}

private func until(seconds: Double = 10, _ condition: () async -> Bool) async -> Bool {
    let deadline = Date().addingTimeInterval(seconds)
    while Date() < deadline {
        if await condition() { return true }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return false
}

@Suite("App folder on Apple systems", .serialized, .timeLimit(.minutes(2)))
struct AppFolderAppleTests {
    /// A watched folder whose seconds last 100 ms.
    private final class Watched {
        let root: URL
        let count = Count()
        let watcher: FolderWatcher
        let settle: FolderSettle

        init() async throws {
            let root = try temporaryFolder()
            let count = count
            let relay = Relay()
            let watcher = FolderWatcher(root: root) { relay.fire() }
            let settle = FolderSettle(
                scanned: FolderStamp().signature,
                read: {
                    count.read()
                    return FolderStamp.read(root)
                },
                observe: { watcher.watch($0) },
                scan: {
                    count.scanned($0)
                    return true
                },
                sleep: { _ in try await Task.sleep(for: .milliseconds(100)) })
            relay.fire = { Task { await settle.changed() } }
            self.root = root
            self.watcher = watcher
            self.settle = settle
            await settle.changed()
            await settle.settled()
        }

        func path(_ name: String) -> URL { root.appendingPathComponent(name) }

        /// Waits for scan number `number`, then makes sure nothing follows.
        func scan(_ number: Int) async -> [String]? {
            guard await until({ count.all.count >= number }) else { return nil }
            try? await Task.sleep(for: .milliseconds(700))
            return count.all.count == number ? count.all.last : nil
        }

        func close() {
            watcher.stop()
            try? FileManager.default.removeItem(at: root)
        }
    }

    private nonisolated final class Relay: @unchecked Sendable {
        var fire: @Sendable () -> Void = {}
    }

    @Test func addingRenamingAndRemovingEachScanOnce() async throws {
        let folder = try await Watched()
        defer { folder.close() }
        #expect(folder.count.all.isEmpty)
        try Data("abc".utf8).write(to: folder.path("a.mkv"))
        #expect(await folder.scan(1) == ["a.mkv"])
        try FileManager.default.moveItem(at: folder.path("a.mkv"), to: folder.path("b.mkv"))
        #expect(await folder.scan(2) == ["b.mkv"])
        try FileManager.default.createDirectory(at: folder.path("Shows"), withIntermediateDirectories: true)
        #expect(await folder.scan(3) == ["Shows", "b.mkv"])
        try Data("abc".utf8).write(to: folder.path("Shows/one.mkv"))
        #expect(await folder.scan(4) == ["Shows", "Shows/one.mkv", "b.mkv"])
        try FileManager.default.removeItem(at: folder.path("b.mkv"))
        #expect(await folder.scan(5) == ["Shows", "Shows/one.mkv"])
    }

    @Test func aGrowingFileAndABurstScanOnce() async throws {
        let folder = try await Watched()
        defer { folder.close() }
        FileManager.default.createFile(atPath: folder.path("big.mkv").path, contents: nil)
        let handle = try FileHandle(forWritingTo: folder.path("big.mkv"))
        for _ in 0..<15 {
            try handle.write(contentsOf: Data(count: 1024))
            try await Task.sleep(for: .milliseconds(60))
            #expect(folder.count.all.isEmpty)
        }
        try handle.close()
        #expect(await folder.scan(1) == ["big.mkv"])
        for index in 0..<30 { try Data("x".utf8).write(to: folder.path("\(index).mkv")) }
        #expect(await folder.scan(2)?.count == 31)
    }

    /// A copy that pauses for longer than the wait changes no folder when it
    /// goes on.
    @Test func aCopyThatGoesOnLaterIsSeen() async throws {
        let folder = try await Watched()
        defer { folder.close() }
        FileManager.default.createFile(atPath: folder.path("slow.mkv").path, contents: nil)
        #expect(await folder.scan(1) == ["slow.mkv"])
        let handle = try FileHandle(forWritingTo: folder.path("slow.mkv"))
        try handle.write(contentsOf: Data(count: 4096))
        try handle.close()
        #expect(await folder.scan(2) == ["slow.mkv"])
    }

    @Test func nothingRunsWhileNothingChanges() async throws {
        let folder = try await Watched()
        defer { folder.close() }
        let reads = folder.count.readCount
        try await Task.sleep(for: .milliseconds(800))
        #expect(folder.count.readCount == reads)
        #expect(folder.count.all.isEmpty)
    }

    /// The app's folder next to the real core, as after a new install.
    private final class Library {
        let root: URL
        let documents: URL
        let memory: URL
        let host: CoreHost
        let count = Count()
        private(set) var removals = 0
        /// `false` makes the folder unreadable.
        let readable = Readable()

        init() throws {
            root = try temporaryFolder()
            documents = root.appendingPathComponent("documents", isDirectory: true)
            try FileManager.default.createDirectory(at: documents, withIntermediateDirectories: true)
            memory = root.appendingPathComponent("app-folder.json")
            host = CoreHost(
                settings: CoreSettings(
                    dataDirectory: root.appendingPathComponent("data", isDirectory: true),
                    cacheDirectory: root.appendingPathComponent("cache", isDirectory: true),
                    documentsDirectory: documents, language: "en-US"),
                secrets: MemorySecretStore(), bookmarks: SecurityScopedBookmarks())
            host.start()
        }

        /// What one launch of the app makes.
        func launch() async -> AppFolderSync {
            let count = count
            let readable = readable
            let host = host
            let sync = AppFolderSync(
                root: documents, file: memory, services: { await host.services() },
                read: {
                    count.read()
                    return readable.value ? FolderStamp.read($0) : nil
                },
                removed: { [weak self] in self?.removals += 1 })
            await sync.start()
            return sync
        }

        func sources() async throws -> [String] {
            try await #require(await host.services()).sources.list().map(\.displayAddress)
        }

        func removeByHand() async throws {
            let services = try #require(await host.services())
            let source = try #require(try await services.sources.list().first)
            try await services.sources.remove(sourceId: source.id)
        }

        func put(_ name: String) throws {
            try Data("not really a video".utf8).write(to: documents.appendingPathComponent(name))
        }

        func delete(_ name: String) throws {
            try FileManager.default.removeItem(at: documents.appendingPathComponent(name))
        }

        /// Waits for the folder's source to be there or gone.
        func becomes(_ expected: [String]) async -> Bool {
            await until(seconds: 20) { (try? await sources()) == expected }
        }

        /// Waits for the change to have been acted on.
        func settled(_ sync: AppFolderSync) async {
            try? await Task.sleep(for: .milliseconds(300))
            await sync.settle?.settled()
        }

        func close() {
            host.shutdown()
            try? FileManager.default.removeItem(at: root)
        }
    }

    private nonisolated final class Readable: @unchecked Sendable {
        private let lock = NSLock()
        private var stored = true
        var value: Bool {
            get { lock.withLock { stored } }
            set { lock.withLock { stored = newValue } }
        }
    }

    @Test func theFolderIsASourceOnlyWhileItHoldsAVideo() async throws {
        let library = try Library()
        defer { library.close() }
        let sync = await library.launch()
        #expect(try await library.sources() == [])
        try library.put("a.srt")
        try library.put("notes.txt")
        await library.settled(sync)
        #expect(try await library.sources() == [])

        try library.put("a.mkv")
        #expect(await library.becomes([appFolderAddress]))
        let services = try #require(await library.host.services())
        let id = try #require(try await services.sources.list().first).id
        let rules = try await services.library.listLibraryFolders(sourceId: id)
        #expect(rules.map(\.path) == [""] && rules.allSatisfy(\.included))

        await library.settled(sync)
        try library.delete("a.mkv")
        #expect(await library.becomes([]))
        #expect(library.removals == 1)

        await library.settled(sync)
        try library.put("b.mp4")
        #expect(await library.becomes([appFolderAddress]))
        // The same source again, so that what was watched is still known.
        #expect(try await services.sources.list().map(\.id) == [id])
        await sync.stop()
        // Thousands of files must not hold up the app.
        #expect(library.count.readCount > 0)
        #expect(library.count.mainThreadReads == 0)
    }

    @Test func anEmptySourceFromAnEarlierVersionIsRemoved() async throws {
        let library = try Library()
        defer { library.close() }
        // Picking the folder in the system's panel is the same source.
        #expect(try library.host.folders.add(library.documents) == appFolderAddress)
        let services = try #require(await library.host.services())
        let draft = SourceDraft(kind: .local, address: appFolderAddress)
        let connection = try await services.sources.startConnect(draft: draft.ffi).result()
        _ = try await connection.save(
            name: "Velox", checkOnOpen: true, selections: [FfiFolderSelection(path: "", kind: .auto)])
        var memory = AppFolderMemory()
        memory.added = true
        memory.save(library.memory)

        let sync = await library.launch()
        #expect(try await library.sources() == [])
        #expect(library.removals == 1)
        await sync.stop()
    }

    @Test func aSourceTheUserRemovedStaysAwayUntilTheFolderWasEmpty() async throws {
        let library = try Library()
        defer { library.close() }
        try library.put("a.mkv")
        let first = await library.launch()
        #expect(try await library.sources() == [appFolderAddress])
        await library.settled(first)
        await first.stop()
        try await library.removeByHand()

        let second = await library.launch()
        try library.put("b.mkv")
        await library.settled(second)
        #expect(try await library.sources() == [])

        try library.delete("a.mkv")
        try library.delete("b.mkv")
        await library.settled(second)
        #expect(try await library.sources() == [])
        #expect(!AppFolderMemory.load(library.memory).added)
        try library.put("c.mkv")
        #expect(await library.becomes([appFolderAddress]))
        await second.stop()
        #expect(library.removals == 0)
    }

    @Test func aFolderThatCannotBeReadIsLeftAlone() async throws {
        let library = try Library()
        defer { library.close() }
        try library.put("a.mkv")
        let first = await library.launch()
        await library.settled(first)
        await first.stop()
        try library.delete("a.mkv")

        library.readable.value = false
        let second = await library.launch()
        await library.settled(second)
        #expect(try await library.sources() == [appFolderAddress])
        #expect(AppFolderMemory.load(library.memory).added)
        #expect(library.removals == 0)
        await second.stop()
    }
}

#if os(macOS)
@Suite("The app under test")
struct TestHostTests {
    @Test func staysOutOfTheWay() {
        #expect(VeloxAppDelegate.hostsUnitTests)
        #expect(NSApp.activationPolicy() == .prohibited)
        #expect(!NSApp.isActive)
        #expect(NSApp.windows.allSatisfy { !$0.isVisible })
    }
}
#endif
