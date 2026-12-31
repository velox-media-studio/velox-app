import Foundation
import Testing
@testable import Velox

@Suite("Seek bar pictures on disk")
struct PreviewCacheTests {
    @Test func theirSizeIsCountedAndClearedWithoutAPlayer() async throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-previews-\(UUID().uuidString)")
        let film = root.appendingPathComponent("previews/local/film")
        try FileManager.default.createDirectory(at: film, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try Data(count: 100).write(to: film.appendingPathComponent("0_1.jpg"))

        let cache = CorePreviewCacheClient(directory: root.path)
        #expect(try await cache.size() == 100)
        try await cache.clear()
        #expect(try await cache.size() == 0)
    }
}
