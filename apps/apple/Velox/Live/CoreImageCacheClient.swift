// The poster and still cache of the Rust core, for the settings page.
import Foundation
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
    }
}
