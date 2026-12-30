// What is kept: pins, library membership, watched marks, and what removing a
// source takes away.
import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

private let titles = ["Copper Kite", "Paper Harbor"]

extension CoreSuite {
    @Suite struct LiveKeeping {
        @Test(.timeLimit(.minutes(4)), arguments: Backend.all)
        func choicesSurviveARestartAndRemovalForgetsSecrets(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.movies(titles, in: "films")
            try fixture.files(2, in: "clips")
            var source = try await fixture.add()
            let films = FolderRef(sourceId: source.id, path: "films")
            let clips = FolderRef(sourceId: source.id, path: "clips")
            var client = fixture.client

            try await client.setPinned(true, folder: clips)
            try await client.setInLibrary(true, folder: films)
            try await eventually("films in the library", within: 60) {
                try await fixture.libraryTitles() == titles
            }

            // A file nothing recognized can be marked, and the mark undone.
            let unknown = try await fixture.page(clips).entries
            try await client.setWatched(true, entries: unknown, in: clips)
            #expect(try await fixture.page(clips).entries.map(\.isSeen) == [true, true])
            try await client.setWatched(false, entries: unknown, in: clips)
            #expect(try await fixture.page(clips).entries.map(\.isSeen) == [false, false])
            try await client.setWatched(true, entries: [unknown[0]], in: clips)

            fixture.relaunch()
            client = fixture.client
            #expect(try await client.pinnedFolders() == [clips])
            #expect(try await fixture.page(clips).entries.map(\.isSeen) == [true, false])
            #expect(try await fixture.libraryTitles() == titles)

            try await client.setInLibrary(false, folder: films)
            try await eventually("films out of the library") { try await fixture.libraryTitles().isEmpty }
            try await client.setInLibrary(true, folder: films)
            try await eventually("films back", within: 60) { try await fixture.libraryTitles() == titles }
            try await client.setPinned(false, folder: clips)
            #expect(try await client.pinnedFolders().isEmpty)

            try await fixture.setup.remove(source: source.id)
            #expect(try await client.sources().isEmpty)
            #expect(try fixture.secrets.list().isEmpty)
            #expect(fixture.host.folders.addresses.isEmpty)
            #expect(try await fixture.libraryTitles().isEmpty)

            // Added again, what was known about its files is still there.
            source = try await fixture.add()
            #expect(source.id == clips.sourceId)
            #expect(try await fixture.page(clips).entries.map(\.isSeen) == [true, false])
        }

        @Test(.timeLimit(.minutes(2))) func folderThatCannotBeSavedLeavesNoBookmark() async throws {
            let fixture = try Fixture(.local)
            defer { fixture.close() }
            await #expect(throws: SourceError.notFound) {
                try await fixture.client.addLocalFolder(fixture.content.appendingPathComponent("absent"))
            }
            #expect(fixture.host.folders.addresses.isEmpty)
            let locked = try fixture.folder("locked")
            try await fixture.client.addLocalFolder(locked)
            try await fixture.client.addLocalFolder(locked)
            #expect(try await fixture.client.sources().count == 1)
            #expect(fixture.host.folders.addresses.count == 1)
        }

        @Test(.timeLimit(.minutes(4)), arguments: Backend.all)
        func fiveThousandFilesAreShown(_ backend: Backend) async throws {
            let fixture = try Fixture(backend)
            defer { fixture.close() }
            try fixture.files(5000, in: "many")
            let source = try await fixture.add()
            let page = FolderModel(client: fixture.client, folder: FolderRef(sourceId: source.id, path: "many"))
            let clock = ContinuousClock()
            let start = clock.now
            page.appear(order: FolderOrder(), showAll: false, revision: 0)
            try await eventually("first rows", within: 120) { !page.entries.isEmpty }
            let first = clock.now - start
            let rows = page.entries.count
            try await eventually("all rows", within: 120) { !page.isReading }
            print("SPEED \(backend.rawValue): first \(rows) rows after \(first), all after \(clock.now - start)")
            #expect(page.entries.count == 5000)
            #expect(page.snapshot?.complete == true)
        }
    }
}
