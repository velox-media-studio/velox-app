import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

/// Makes bookmarks that can never be opened again.
nonisolated private struct UnopenableBookmarks: FolderBookmarks {
    func makeBookmark(for url: URL) throws -> Data { Data(url.path.utf8) }
    func resolve(_ bookmark: Data) throws -> (url: URL, isStale: Bool) {
        throw FfiLocalRootError.PermissionDenied
    }
    func startAccess(to url: URL) -> Bool { false }
    func stopAccess(to url: URL) {}
}

extension CoreSuite {
    /// What the settings page and a folder's menu do with a saved source.
    @Suite struct LiveSettings {
        @Test(.timeLimit(.minutes(3)), arguments: Backend.all)
        func nameFoldersCountsAndScans(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.movies(["Copper Kite"], in: "films")
            try fixture.files(2, in: "clips")
            let source = try await fixture.add()
            let root = FolderRef(sourceId: source.id)

            // Counting the videos of one folder.
            let summaries = fixture.client.summarize(source: source.id, paths: ["clips"])
            let summary = try #require(try await summaries.next())
            #expect(summary.path == "clips")
            #expect(summary.videoCount == 2)
            #expect(try await summaries.next() == nil)

            _ = try await fixture.setup.suggestFolders(source: source.id).result()

            try await fixture.setup.rename(source: source.id, name: "Shelf")
            try await fixture.setup.setCheckOnOpen(source: source.id, checkOnOpen: false)

            // For a local folder everything is in the library from the start.
            let rules = [LibraryFolderRule(path: "films", included: true, kind: .movie)]
            try await fixture.setup.setLibraryFolders(source: source.id, rules: rules)
            try await eventually("first film", within: 60) {
                try await fixture.libraryTitles().contains("Copper Kite")
            }

            // A scan asked for by hand finds what was added since.
            let services = try await fixture.services
            try await eventually("scans over", within: 60) {
                services.core.scanStates().allSatisfy { $0.phase.isFinal }
            }
            try fixture.movies(["Paper Harbor"], in: "films")
            try await fixture.client.startScan(root)
            try await eventually("second film", within: 60) {
                try await fixture.libraryTitles().contains("Paper Harbor")
            }

            fixture.relaunch()
            let saved = try #require(try await fixture.client.sources().first)
            #expect(saved.name == "Shelf")
            #expect(!saved.checkOnOpen)
            let folders = try await fixture.setup.libraryFolders(source: source.id)
            #expect(folders.contains { $0.path == "films" && $0.included && $0.kind == .movie })
        }

        @Test(.timeLimit(.minutes(3)), arguments: Backend.remote)
        func loginAndAddressAreCheckedBeforeSaving(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.files(1, in: "clips")
            let source = try await fixture.add()
            let folder = FolderRef(sourceId: source.id, path: "clips")

            var update = ConnectionUpdate()
            update.password = "not-the-password"
            do {
                try await fixture.setup.updateConnection(source: source.id, update: update).result()
                Issue.record("a wrong password was saved")
            } catch SourceError.wrongPassword {}
            // The old login is still the one in use.
            #expect(try await fixture.page(folder).entries.count == 1)

            update.password = livePassword
            try await fixture.setup.updateConnection(source: source.id, update: update).result()

            // Another way to the same server. A certificate is left out here:
            // it belongs to the address it was confirmed for.
            guard backend != .webdavTLS else { return }
            let second = try Relay(to: Backend.port(backend.portKey))
            defer { second.stop() }
            let old = try #require(fixture.relay)
            var moved = ConnectionUpdate()
            moved.address = fixture.address().replacingOccurrences(of: ":\(old.port)", with: ":\(second.port)")
            try await fixture.setup.updateConnection(source: source.id, update: moved).result()
            old.mode = .down
            #expect(try await fixture.page(folder).entries.count == 1)
            #expect(try await fixture.client.sources().first?.displayAddress.contains(":\(second.port)") == true)
        }

        @Test(.timeLimit(.minutes(2))) func aFolderThatCannotBeSavedLeavesNoBookmark() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            let host = CoreHost(
                settings: sandbox.settings, secrets: MemorySecretStore(), bookmarks: UnopenableBookmarks())
            host.start()
            defer { host.shutdown() }
            let client = CoreSourcesClient(host: host)

            await #expect(throws: SourceError.self) { try await client.addLocalFolder(films) }
            #expect(host.folders.addresses.isEmpty)
            #expect(try await client.sources().isEmpty)
        }
    }
}
