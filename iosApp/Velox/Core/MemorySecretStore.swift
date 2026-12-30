import Foundation
@preconcurrency import VeloxCoreBindings

/// Passwords kept in memory only, for tests and Debug runs that must not touch
/// the keychain.
nonisolated final class MemorySecretStore: FfiSecretStore, @unchecked Sendable {
    private let lock = NSLock()
    private var secrets: [String: String] = [:]

    func load(reference: String) throws -> String? {
        lock.withLock { secrets[reference] }
    }

    func save(reference: String, secret: String) throws {
        lock.withLock { secrets[reference] = secret }
    }

    func delete(reference: String) throws {
        lock.withLock { secrets[reference] = nil }
    }

    func list() throws -> [String] {
        lock.withLock { Array(secrets.keys) }
    }
}
