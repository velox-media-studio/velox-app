import Foundation
import Security
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

/// The parts of the core layer that only exist on Apple systems.
@Suite("Core on Apple systems", .serialized)
struct CoreAppleTests {
    @Test func everyServerFailureOfTheCoreIsKept() {
        let cases: [(FfiServerFailure, ServerFailure)] = [
            (.addressChanged(address: "https://a.test"), .addressChanged(address: "https://a.test")),
            (.tooOld(version: "10.8", minimum: "10.9"), .tooOld(version: "10.8", minimum: "10.9")),
            (.accountDisabled, .accountDisabled), (.timedOut, .timedOut),
            (.differentServer, .differentServer),
        ]
        for (core, shown) in cases { #expect(ServerFailure(core) == shown) }
    }

    @Test func onlyAServerDiscIsMarkedAsOne() {
        #expect(FolderEntry.isServerDisc(name: "Film.mkv", path: "lib/item.v.disc.m2ts", isFolder: false))
        #expect(!FolderEntry.isServerDisc(name: "a.b.disc.m2ts", path: "films/a.b.disc.m2ts", isFolder: false))
        #expect(!FolderEntry.isServerDisc(name: "Film.mkv", path: "lib/item.v.mkv", isFolder: false))
    }

    @Test func aFoundServerFileKeepsWhereItIs() {
        let found = SearchFile(FfiSearchFile(
            sourceId: 1, sourceName: "Study", path: "Face / Off.mkv", fileId: 2, isDir: false,
            sizeBytes: 3, owner: nil, available: true, openPath: "lib/item.v.mkv"))
        #expect(found.location == "lib/item.v.mkv")
        #expect(found.shownNames == ["Face / Off.mkv"])
        #expect(SourcesSession.parent(of: found) == FolderRef(sourceId: 1, path: "lib"))
    }

    @Test func keychainKeepsASecretOnThisDeviceOnly() throws {
        let service = "velox-test." + UUID().uuidString
        // The login keychain is left to the test below, which forbids dialogs.
        let store = KeychainSecretStore(service: service, keychains: [.dataProtection])
        do {
            try store.save(reference: "one", secret: "first")
        } catch FfiSecretStoreError.Unavailable {
            try Test.cancel("This build is not signed, so the system refuses the data protection keychain.")
        }
        defer { try? store.delete(reference: "one") }
        try exercise(store)

        try store.save(reference: "one", secret: "kept")
        let query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: "one",
            kSecUseDataProtectionKeychain: true, kSecReturnAttributes: true,
        ]
        var result: CFTypeRef?
        #expect(SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess)
        let attributes = try #require(result as? [String: Any])
        #expect(attributes[kSecAttrAccessible as String] as? String
            == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        #expect(attributes[kSecAttrSynchronizable as String] as? Bool != true)
    }

    #if os(macOS)
    /// An unsigned Mac build ends up in the login keychain. Dialogs are off
    /// while this runs, so a locked keychain fails instead of asking.
    @Test func macFallsBackToTheLoginKeychain() throws {
        SecKeychainSetUserInteractionAllowed(false)
        defer { SecKeychainSetUserInteractionAllowed(true) }
        let store = KeychainSecretStore(service: "velox-test." + UUID().uuidString)
        do {
            try store.save(reference: "one", secret: "first")
        } catch let error as FfiSecretStoreError {
            try Test.cancel("No keychain can be used here without a dialog: \(error)")
        }
        defer { try? store.delete(reference: "one") }
        try exercise(store)
    }
    #endif

    private func exercise(_ store: KeychainSecretStore) throws {
        #expect(try store.load(reference: "one") == "first")
        try store.save(reference: "one", secret: "second")
        #expect(try store.load(reference: "one") == "second")
        #expect(try store.list() == ["one"])
        try store.delete(reference: "one")
        try store.delete(reference: "one")
        #expect(try store.load(reference: "one") == nil)
        #expect(try store.list().isEmpty)
    }

    @Test func keychainStatusesBecomeStoreErrors() {
        #expect("\(KeychainSecretStore.error(errSecInteractionNotAllowed))" == "\(FfiSecretStoreError.Locked)")
        #expect("\(KeychainSecretStore.error(errSecMissingEntitlement))" == "\(FfiSecretStoreError.Unavailable)")
        #expect("\(KeychainSecretStore.error(errSecDecode))" == "\(FfiSecretStoreError.Failed)")
    }

    @Test func systemBookmarkFollowsARenameAndReportsADeletedFolder() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-bookmark-" + UUID().uuidString, isDirectory: true)
            .resolvingSymlinksInPath()
        let films = root.appendingPathComponent("films", isDirectory: true)
        try FileManager.default.createDirectory(at: films, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = LocalRootStore(
            file: root.appendingPathComponent("folders.json"),
            documents: nil,
            bookmarks: SecurityScopedBookmarks()
        )
        let address = try store.add(films)
        let first = try store.resolve(address: address)
        #expect(URL(fileURLWithPath: first.path).lastPathComponent == "films")
        store.release(token: first.token)

        let moved = root.appendingPathComponent("moved", isDirectory: true)
        try FileManager.default.moveItem(at: films, to: moved)
        let second = try store.resolve(address: address)
        #expect(URL(fileURLWithPath: second.path).lastPathComponent == "moved")
        store.release(token: second.token)

        try FileManager.default.removeItem(at: moved)
        #expect(throws: FfiLocalRootError.self) { _ = try store.resolve(address: address) }
        #expect(store.activeGrantCount == 0)
    }

    @Test func networkWatcherDoesNotReportWhereThingsStand() async throws {
        let reports = Reports()
        let watcher = NetworkWatcher { reports.add() }
        try await Task.sleep(for: .milliseconds(1500))
        #expect(reports.count == 0)
        withExtendedLifetime(watcher) {}
    }
}

nonisolated private final class Reports: @unchecked Sendable {
    private let lock = NSLock()
    private var total = 0
    var count: Int { lock.withLock { total } }
    func add() { lock.withLock { total += 1 } }
}
