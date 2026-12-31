// The seek bar pictures kept by the Rust core, for the settings page. Neither
// call needs a player.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated struct CorePreviewCacheClient: ImageCacheClient {
    let directory: String

    func size() async throws -> UInt64 {
        await Task.detached { [directory] in previewCacheSize(cacheDir: directory) }.value
    }

    func clear() async throws {
        await Task.detached { [directory] in clearPreviewCache(cacheDir: directory) }.value
    }
}
