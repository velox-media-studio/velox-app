// Adding a source and reading its folders, through the screens' own models.
import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

private let titles = ["Copper Kite", "Paper Harbor", "Quiet Meridian"]

extension CoreSuite {
    @Suite struct LiveFlows {
        @Test(.timeLimit(.minutes(3)), arguments: Backend.all)
        func addedFolderIsScannedIntoTheLibrary(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.movies(titles, in: "films")
            try fixture.folder("notes")
            let store = SourcesStore(client: fixture.client)
            store.start()
            var phases: [ScanPhase] = []
            let updates = fixture.client.updates()
            let watching = Task {
                for await case .scan(let scan) in updates { phases.append(scan.phase) }
            }
            defer { watching.cancel() }

            if backend == .local {
                try await fixture.client.addLocalFolder(fixture.content)
            } else {
                try await shareOrFolderIsListed(fixture)
                let model = fixture.form(address: fixture.address())
                try await fixture.connect(model)
                try #require(model.page == .folders, "\(String(describing: model.problem))")
                await model.suggestTask?.value
                guard case .loaded = model.suggestions else {
                    Issue.record("suggestions: \(model.suggestions)")
                    return
                }
                #expect(model.folders.map(\.path).contains("films"), "\(model.folders.map(\.path))")
                // Only "films": drop whatever was picked for us first.
                for path in model.picks.paths {
                    model.toggle(path)
                }
                model.toggle("films")
                #expect(Array(model.picks.paths) == ["films"])
                let source = try await fixture.save(model, includingFolders: true)
                #expect(source.kind == (backend == .smb ? .smb : .webdav))
                #expect(source.username == "alice")
            }

            try await eventually("source in the list", within: 30) { store.state.sources.count == 1 }
            try await eventually("end of the scan", within: 90) { phases.contains(where: \.isFinal) }
            guard case .completed(let added, _, _) = phases.last(where: \.isFinal) else {
                Issue.record("scan ended as \(phases)")
                return
            }
            #expect(added == 3)
            #expect(phases.contains { !$0.isFinal }, "no progress before the end: \(phases)")
            #expect(try await fixture.libraryTitles() == titles)
            try await eventually("count in the list") { store.state.sources.first?.libraryItemCount == 3 }
        }

        /// Connecting to the server itself shows its shares or folders.
        private func shareOrFolderIsListed(_ fixture: Fixture) async throws {
            let model = fixture.form(address: fixture.address(serverRoot: true))
            defer { model.discard() }
            try await fixture.connect(model)
            try #require(model.page == .folders, "\(String(describing: model.problem))")
            model.openBrowser()
            await model.browseTask?.value
            let expected = fixture.backend == .smb ? "media" : fixture.name
            let listed = model.browser?.folders.map(\.name) ?? []
            #expect(listed.contains(expected), "\(listed)")
        }

        @Test(.timeLimit(.minutes(2)), arguments: Backend.all)
        func foldersAreReadQuicklyAndShowNewFiles(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.files(3, in: "clips")
            let source = try await fixture.add()
            let folder = FolderRef(sourceId: source.id, path: "clips")

            let first = try await fixture.snapshots(folder)
            #expect(first.last?.complete == true)
            #expect(first.last?.stale == false)
            #expect(first.last?.entries.count == 3)

            try fixture.files(4, in: "clips")
            let model = try await fixture.page(folder)
            #expect(model.phase == .loaded)
            #expect(model.entries.count == 4)
            #expect(model.problem == nil)
        }

        @Test(.timeLimit(.minutes(3)), arguments: Backend.remote)
        func slowServerShowsOldContentFirst(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.files(3, in: "seen")
            try fixture.files(2, in: "unseen")
            let source = try await fixture.add()
            let seen = FolderRef(sourceId: source.id, path: "seen")
            _ = try await fixture.snapshots(seen)
            try fixture.files(4, in: "seen")
            fixture.relay?.mode = .slow(milliseconds: 700)

            // Never read: a skeleton first, then the content.
            let model = FolderModel(client: fixture.client, folder: FolderRef(sourceId: source.id, path: "unseen"))
            model.appear(order: FolderOrder(), showAll: false, revision: 0)
            try await eventually("skeleton", within: 30) { model.showsSkeleton }
            try await eventually("slow read", within: 90) { !model.isReading }
            #expect(model.phase == .loaded)
            #expect(model.entries.count == 2)

            // Read before: the old list at once, then the new one.
            let all = try await fixture.snapshots(seen)
            #expect(all.first?.stale == true)
            #expect(all.first?.complete == true)
            #expect(all.first?.refreshProblem == nil)
            #expect(all.first?.entries.count == 3)
            #expect(all.last?.stale == false)
            #expect(all.last?.entries.count == 4)
        }

        @Test(.timeLimit(.minutes(3)), arguments: Backend.remote)
        func unreachableServerKeepsOldContentAndRecovers(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.files(3, in: "clips")
            try fixture.files(1, in: "unseen")
            let source = try await fixture.add()
            let folder = FolderRef(sourceId: source.id, path: "clips")
            let model = try await fixture.page(folder)
            #expect(model.entries.count == 3)

            fixture.relay?.mode = .down
            model.load(order: FolderOrder(), showAll: false)
            try await eventually("offline", within: 90) { !model.isReading }
            #expect(model.phase == .loaded)
            #expect(model.entries.count == 3)
            #expect(model.isOffline, "\(String(describing: model.problem))")
            await #expect(throws: SourceError.offline) {
                _ = try await fixture.snapshots(FolderRef(sourceId: source.id, path: "unseen"))
            }
            await #expect(throws: SourceError.offline) {
                try await fixture.client.reconnect(source: source.id)
            }
            #expect(try await fixture.client.sources().first?.state == .offline)

            fixture.relay?.mode = .pass
            try fixture.files(4, in: "clips")
            try await fixture.client.reconnect(source: source.id)
            model.load(order: FolderOrder(), showAll: false)
            try await eventually("fresh again", within: 60) { !model.isReading }
            #expect(model.problem == nil)
            #expect(model.entries.count == 4)
            #expect(try await fixture.client.sources().first?.state == .online)
        }

        @Test(.timeLimit(.minutes(2)), arguments: Backend.all)
        func deletedFolderSaysSo(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.files(2, in: "gone")
            let source = try await fixture.add()
            let model = try await fixture.page(FolderRef(sourceId: source.id, path: "gone"))
            #expect(model.entries.count == 2)

            try FileManager.default.removeItem(at: fixture.content.appendingPathComponent("gone"))
            model.load(order: FolderOrder(), showAll: false)
            try await eventually("folder gone", within: 60) { !model.isReading }
            #expect(model.phase == .failed(.notFound), "\(model.phase)")
            #expect(model.entries.isEmpty)
        }
    }
}
