// Artwork from the Rust core.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated struct CoreArtworkSource: ArtworkSource {
    let host: CoreHost

    func request(imageId: UInt64, minWidthPx: UInt32) -> any ArtworkFetch {
        CoreArtworkFetch(host: host, imageId: imageId, minWidthPx: minWidthPx)
    }
}

/// The core may still be opening, so its request is made inside `load`.
nonisolated final class CoreArtworkFetch: ArtworkFetch, @unchecked Sendable {
    private let host: CoreHost
    private let imageId: UInt64
    private let minWidthPx: UInt32
    private let lock = NSLock()
    private var request: FfiImageRequest?
    private var cancelled = false

    init(host: CoreHost, imageId: UInt64, minWidthPx: UInt32) {
        self.host = host
        self.imageId = imageId
        self.minWidthPx = minWidthPx
    }

    func load() async throws -> String {
        let services: CoreServices
        do {
            services = try await host.openServices()
        } catch SourceError.storage {
            throw ArtworkError.storage
        } catch {
            throw ArtworkError.closed
        }
        let made = services.core.imageRequest(imageId: imageId, minWidthPx: minWidthPx)
        let stopped = lock.withLock {
            request = made
            return cancelled
        }
        if stopped { made.cancel() }
        do {
            return try await made.load().path
        } catch let error as FfiImageError {
            throw ArtworkError(error)
        }
    }

    func cancel() {
        let made = lock.withLock {
            cancelled = true
            return request
        }
        made?.cancel()
    }
}

nonisolated extension ArtworkError {
    init(_ error: FfiImageError) {
        switch error {
        case .NotAvailable: self = .notAvailable
        case .Unreachable: self = .unreachable
        case .Broken: self = .broken
        case .Cancelled: self = .cancelled
        case .Closed: self = .closed
        case .Storage: self = .storage
        }
    }
}
