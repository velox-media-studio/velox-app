// The poster and still cache of the Rust core, for the settings page.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated struct CoreImageCacheClient: ImageCacheClient {
    let host: CoreHost
    /// Where the player keeps its compiled shaders, in the app.
    var playerCacheDirectory: String?

    func size() async throws -> UInt64 {
        let services = try await host.openServices()
        return try await coreCall { try await services.core.imageCacheSize() }
    }

    /// Pictures still loading come back cancelled, and are asked for again.
    func clear() async throws {
        let services = try await host.openServices()
        try await coreCall { try await services.core.clearImageCache() }
        // Compiled shaders are a cache too, and the only other way to drop
        // one that has gone bad is to update the app or the system.
        guard let playerCacheDirectory else { return }
        await Task.detached { clearShaderCache(cacheDir: playerCacheDirectory) }.value
    }
}
