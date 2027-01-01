import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

extension CoreSuite {
    @Suite struct Search {
        @Test(.timeLimit(.minutes(5))) func oneQueryFillsEveryGroup() async throws {
            let fixture = try await LibraryFixture.make()
            defer { fixture.remove() }
            let client = CoreSearchClient(host: fixture.host)

            let movie = try await client.search(SearchQuery(text: "amber lantern"))
            let best = try #require(movie.best)
            #expect(best.title == "Amber Lantern")
            #expect(best.mediaType == .movie)
            #expect(best.year == 2019)
            #expect(best.genres == ["Drama"])
            #expect(best.poster != nil)
            #expect(best.available)
            #expect(!best.watched)
            // The movie stands for its file; the folder is listed by its name.
            #expect(movie.files.items.map(\.path) == ["Amber Lantern"])
            #expect(movie.files.items.first?.isDirectory == true)
            #expect(movie.files.items.first?.sourceName == "films")

            let show = try await client.search(SearchQuery(text: "harbor lights 2"))
            #expect(show.episodes.items.map(\.showTitle).allSatisfy { $0 == "Harbor Lights" })
            #expect(show.episodes.items.map { [$0.seasonNumber, $0.episodeNumber] } == [[1, 2], [2, 2]])
            #expect(show.episodes.items.first?.title == "Part 1.2")

            let loose = try await client.search(SearchQuery(text: "loose"))
            let file = try #require(loose.files.items.first)
            #expect(file.path == "Camera/loose.mkv")
            #expect(file.name == "loose.mkv")
            #expect(file.fileId != nil)
            #expect(file.owner == nil)
            #expect(file.sizeBytes == 4 * 1024 * 1024)

            let scoped = try await client.search(SearchQuery(
                text: "e01",
                scope: SearchScope(sourceId: fixture.seriesId, folder: "Harbor Lights/Season 2")))
            #expect(scoped.here.items.map(\.name) == ["Harbor Lights S02E01.mkv"])
            guard case .episode(_, _, "Harbor Lights", 2, 1, "Part 2.1")? = scoped.here.items.first?.owner
            else {
                Issue.record("owner: \(String(describing: scoped.here.items.first?.owner))")
                return
            }

            let limited = try await client.search(SearchQuery(text: "a", limit: 1))
            #expect(limited.media.items.count == 1)
            #expect(limited.media.hasMore)

            #expect(try await client.search(SearchQuery(text: "   ")).isEmpty)
            #expect(try await client.personWorks(id: 999_999).isEmpty)
        }

        @Test(.timeLimit(.minutes(5))) func theLatestInputWins() async throws {
            let fixture = try await LibraryFixture.make()
            defer { fixture.remove() }
            let client = CoreSearchClient(host: fixture.host)

            // As typing does: each call starts before the one before has ended.
            let inputs = ["a", "am", "amb", "ambe", "amber"]
            let calls = inputs.map { text in
                Task { try await client.search(SearchQuery(text: text)) }
            }
            for call in calls.dropLast() {
                await #expect(throws: CancellationError.self) { try await call.value }
            }
            let latest = try await calls[calls.count - 1].value
            #expect(latest.best?.title == "Amber Lantern")
        }
    }
}
