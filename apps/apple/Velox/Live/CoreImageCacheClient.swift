// The poster and still cache of the Rust core, for the settings page.
import Foundation
import VeloxPlayer
@preconcurrency import VeloxCoreBindings

nonisolated struct CoreImageCacheClient: ImageCacheClient {
    let host: CoreHost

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
        let directory = await PlayerModel.cacheDirectory()
        await Task.detached { clearShaderCache(cacheDir: directory) }.value
    }
}
