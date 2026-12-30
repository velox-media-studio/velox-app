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

    @Test func theFolderBecomesASourceOnceAndStaysRemoved() async throws {
        let root = try temporaryFolder()
        defer { try? FileManager.default.removeItem(at: root) }
        let documents = root.appendingPathComponent("documents", isDirectory: true)
        try FileManager.default.createDirectory(at: documents, withIntermediateDirectories: true)
        let memory = root.appendingPathComponent("app-folder.json")
        let settings = CoreSettings(
            dataDirectory: root.appendingPathComponent("data", isDirectory: true),
            cacheDirectory: root.appendingPathComponent("cache", isDirectory: true),
            documentsDirectory: documents, language: "en-US")
        let host = CoreHost(settings: settings, secrets: MemorySecretStore(), bookmarks: SecurityScopedBookmarks())
        host.start()
        defer { host.shutdown() }
        let services = try #require(await host.services())
        let count = Count()
        func sync() -> AppFolderSync {
            AppFolderSync(
                root: documents, file: memory, services: { await host.services() },
                read: {
                    count.read()
                    return FolderStamp.read($0)
                })
        }

        // Picking the folder in the system's panel is the same source.
        #expect(try host.folders.add(documents) == appFolderAddress)
        let first = sync()
        await first.start()
        var sources = try await services.sources.list()
        #expect(sources.map(\.displayAddress) == [appFolderAddress])
        #expect(first.hasContent == false)
        let rules = try await services.library.listLibraryFolders(sourceId: sources[0].id)
        #expect(rules.map(\.path) == [""] && rules.allSatisfy(\.included))

        let empty = AppFolderMemory.load(memory).scanned
        try Data("not really a video".utf8).write(to: documents.appendingPathComponent("a.mkv"))
        #expect(await until(seconds: 20) { AppFolderMemory.load(memory).scanned != empty })
        #expect(first.hasContent == true)
        await first.stop()

        try await services.sources.remove(sourceId: sources[0].id)
        let second = sync()
        await second.start()
        sources = try await services.sources.list()
        #expect(sources.isEmpty)
        #expect(second.hasContent == true)
        await second.stop()
        // Thousands of files must not hold up the app.
        #expect(count.readCount > 0)
        #expect(count.mainThreadReads == 0)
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
