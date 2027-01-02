import Foundation
import Testing
@testable import Velox

@Suite("What the app keeps on the device")
struct StorageUsageTests {
    @Test func everyKindIsCountedOnceAndAddsUpToTheTotal() async throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-storage-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        func file(_ path: String, _ bytes: Int) throws {
            let url = root.appendingPathComponent(path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(count: bytes).write(to: url)
        }
        try file("data/velox.db-wal", 30)
        try file("data/folders.json", 7)
        try file("cache/images/ab/poster.jpg", 100)
        try file("cache/4/listing", 20)
        try file("player/previews/local/film/0_1.jpg", 50)
        try file("player/subtitles/a.ass", 5)
        try file("documents/film.mkv", 400)

        let settings = CoreSettings(
            dataDirectory: root.appendingPathComponent("data"),
            cacheDirectory: root.appendingPathComponent("cache"),
            documentsDirectory: root.appendingPathComponent("documents"),
            language: "en-US"
        )
        let usage = await CoreStorageClient(
            settings: settings, playerCacheDirectory: root.appendingPathComponent("player").path
        ).usage()
        func bytes(_ kind: StorageKind) -> UInt64? { usage.items.first { $0.kind == kind }?.bytes }

        #expect(bytes(.database) == 30)
        #expect(bytes(.images) == 100)
        #expect(bytes(.folderListings) == 20)
        #expect(bytes(.previews) == 50)
        #expect(bytes(.subtitles) == 5)
        #expect(bytes(.documents) == 400)
        // The test host's own bundle is the app here, so only check it is there.
        #expect((bytes(.app) ?? 0) > 0)
        #expect(usage.totalBytes == usage.items.reduce(0) { $0 + $1.bytes })
        #expect(usage.items.last?.kind == .other)
        #expect(usage.database.walBytes == 30)
    }

    @Test func emptyKindsAreLeftOutButTheDatabaseAndCachesStay() {
        let usage = StorageUsage(items: [
            StorageItem(kind: .app, bytes: 5, files: 1),
            StorageItem(kind: .database, bytes: 0, files: 0),
            StorageItem(kind: .images, bytes: 0, files: 0),
            StorageItem(kind: .subtitles, bytes: 0, files: 0),
            StorageItem(kind: .other, bytes: 3, files: 2),
        ])
        #expect(StorageRules.shown(usage).map(\.kind) == [.app, .database, .images, .other])
        #expect(StorageRules.clearable(.images) && StorageRules.clearable(.previews))
        #expect(!StorageRules.clearable(.database) && !StorageRules.clearable(.documents))
    }

    @Test func tablesBeyondTheListedOnesBecomeOneLine() {
        let many = DatabaseUsage(tables: (1...(StorageRules.listedTables + 3)).map {
            DatabaseTableUsage(name: "t\($0)", bytes: UInt64(100 - $0))
        })
        let tables = StorageRules.tables(many)
        #expect(tables.named.count == StorageRules.listedTables)
        #expect(tables.rest?.count == 3)
        #expect(tables.rest?.bytes == 91 + 90 + 89)
        #expect(StorageRules.tables(DatabaseUsage()).rest == nil)
    }
}
